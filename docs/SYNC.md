# Sync and version history

How Jasper keeps a vault the same on several devices through storage you
own, and how every version of a file stays available afterwards. It does what
Obsidian Sync does without Obsidian's server. The remote is a **private git
repository** or a **WebDAV share**, and no Jasper-operated service sits in
between.

Security details are in [SECURITY.md](SECURITY.md) (sections 1, 2 and 9).
The rules the code must keep are in [AGENTS.md](../AGENTS.md).

## 1. Enabling it

Sync is off by default. It is built with the `sync` Cargo feature:

```bash
cargo tauri dev --features sync      # from src-tauri/
cargo tauri build --no-sign --features sync
```

A build without it has no Sync tab and no sync button in the status bar.
Version history there shows the local File Recovery snapshots only.

## 2. Setting up a vault

Open **Settings → Sync**.

| | Private git repository | WebDAV share |
|---|---|---|
| Address | `https://`, `ssh://`, `git@host:path`, or an absolute local path | `https://` only (`http://` on localhost only) |
| Credentials | Your own git setup: credential helper or ssh agent | User name and a password, stored in the OS keychain |
| Extra | Branch (default `main`); a readable copy of each file at its real path, on by default | |
| Works with | GitHub, GitLab, Gitea, a bare repository on a disk | Nextcloud, ownCloud, SFTPGo, Apache `mod_dav`, `rclone serve webdav` |

**Connect** reads the remote first and shows what is already there: the other
devices, how many files it holds, and whether those devices sync a vault with
another name. It also warns if this vault sits in a folder that another
program syncs (Dropbox, iCloud Drive, OneDrive). Two engines rewriting the
same files race each other. A native dialog then asks to confirm. Nothing is
written to the remote, and no password is stored, before you answer OK.

A password is never read back. The panel only says whether one is stored. A
new one replaces it through the same confirmed path.

### Settings

| Setting | Default | Notes |
|---|---|---|
| Device name | `Jasper` | Shown on the other devices and next to each version |
| When a file is edited on two devices at once | Merge the changes | Or keep the other device's file and save a conflicted copy |
| Excluded folders | none | One folder per line, compared without regard to case |
| File types | images, audio, video and PDFs on; other files off | Notes, canvases and bases always sync |
| Maximum file size | 100 MB | Larger files are skipped and logged |
| Keep earlier versions and deleted files | 90 days | `0` keeps them forever |
| Check for changes every | 30 seconds | 5 to 600 |

These belong to the device, not to the vault. Another device syncing the same
vault can make its own choices.

## 3. How it works

### No server, so every object has one writer

A sync service decides which change wins. Nothing does here, so the layout
makes the question moot. Each device writes under its own name and nothing
else, and every version object is immutable.

```text
jasper-sync/
  devices/<deviceId>.json                device index: name, vault label, app
  devices/<deviceId>/t/<shard>.json      that device's state table, 16 shards
  devices/<deviceId>/v/<pathKey>/<ULID>  version objects
<vault path>                             readable copy (git remotes only)
```

- A **version object** is `"JSV1"`, a header length, a JSON header (`path`,
  `prev`, `prev_path`, `ts`, `mtime`, `size`, `hash`, `device`, `deleted`) and
  the content.
- A **deletion is a version object** with `deleted: true` and no content. The
  history, the deleted files and Restore all read that one format. There is no
  second log to keep consistent.
- The **state table** says, for each path, the newest version *this device*
  wrote.
- The newest version of a path on the remote is the entry with the greatest id
  across all devices' tables. That stands in for the server's "latest
  version".

The format is not interoperable with Obsidian Sync or any other tool.

### One cycle

The sync thread for a vault runs one cycle at a time:

1. **Refresh** the remote (a `git fetch`, or a listing on WebDAV).
2. **Load** every device's index and table. One unreadable document fails the
   whole cycle. Acting on half a picture of the remote is how a sync engine
   deletes the wrong thing.
3. **Join and repair.** Make this device known under its current name. Then
   settle any table a crash left ahead of what was actually written.
4. **Scan** the vault. A folder that cannot be read fails the cycle too, for
   the same reason: a partial scan would look like deletions.
5. **Plan** every path, **act**, then **publish** the writes in one push.

### The decision for one path

Comparing three things: the *base* (the remote state this device last agreed
on), the file on disk, and the remote's newest version.

| Situation | Action |
|---|---|
| Remote changed, local did not | Download, keeping the file's modification time |
| Local changed, remote did not | Upload a new version |
| Local deleted | Write a deletion |
| Deleted elsewhere, untouched here | Delete here, the way this vault deletes files |
| Both changed, it is Markdown | Three-way merge against the base |
| Both changed, nothing to merge against, or not Markdown | The file with the newer modification time wins. A tie goes to the remote |
| Deleted elsewhere, edited here | The local file survives and is uploaded again |
| Both sides already equal, or deleted on both | Nothing moves, but the base is updated to say so |

Two things are deliberately better than Obsidian's:

- **The merge is a real three-way merge.** Obsidian applies one diff on top of
  the other text and drops any hunk that no longer fits. Here a region changed
  by both sides is always reported, never lost quietly.
- **An edit is never erased by a merge.** The local text as it was before the
  merge is uploaded as a version first, so it stays in the history.

With *Merge the changes* (the default), regions changed by one side are taken
from that side. Where both changed the same lines, the remote lines win and no
markers are written. With *save a conflicted copy*, the remote file is kept.
The local text is then saved beside it as `Name (Conflicted copy <device>
<time>).md`.

A **rename** is recognised by content within one cycle, and the history of the
file follows it.

### When it runs

- **When the vault changes.** The watcher wakes the thread. It waits 5.5
  seconds after the last change, so a burst of saves is one cycle, and nothing
  runs while someone is still saving.
- **On the poll**, every 30 seconds by default, for changes made elsewhere.
- **When you ask**, from the status-bar menu or the settings.
- **After a failure**, again after 5 seconds, doubling to 5 minutes. A little
  jitter keeps devices that failed together from retrying together.
- **Not too often per file.** A file that changes again right after it synced
  waits 10, 20 or 30 seconds by its size. A file modified in the last 5
  seconds is left alone, because it is probably still being written.

## 4. Safety

- **An empty vault does not delete everything.** Suppose this device synced
  files before, the vault now has none, and the remote still has some. Sync
  then pauses and nothing is deleted. That is more often the wrong folder or an
  unmounted disk than a deliberate delete-all. A new device with an empty
  vault downloads normally.
- **Many deletions at once pause too.** A cycle that would delete more than
  50 files stops before anything changes. That only counts when they are also
  more than half of the last synced set.
- **Resume anyway** approves one of those two pauses for ten minutes. An
  approval given for an empty vault cannot approve a mass deletion an hour
  later.
- **Everything or nothing.** A cycle that cannot see the whole vault, or the
  whole remote, changes nothing.
- **What never syncs.** Dot-prefixed paths, so `.jasper/` (plugins, themes,
  settings, hotkeys) never travels. A remote can never plant any of them. A
  vault folder named `jasper-sync` does not sync either.
- **The remote is untrusted.** Every document read back is size-capped and
  validated. Paths must be safe vault paths, and devices and versions must be
  well-formed. Content is checked against its hash before it is written.
- **A download is one of the app's own saves.** It goes through the same
  serialized write queue as an edit. What it replaces is snapshotted into
  File Recovery first (notes only).
- **A file saved while a cycle runs is left alone.** Every write and delete
  first checks, in the same queued job, that the file is still the one the scan
  saw. If not, that path waits for the next cycle.
- **Nothing is overwritten before it is saved.** When the local copy cannot be
  stored, the file on disk stays as it is.
- **A vault closed or switched mid-cycle** ends the cycle. Nothing more is
  written through it, and nothing is recorded as a failure.
- **Version history can only put files back** at paths that may sync, never
  into `.jasper/`.
- **Names that differ only in letter case (or accent encoding) are one file**
  on macOS and Windows. Two devices on case-sensitive storage can still put
  `Note.md` and `note.md` on the remote. A device then never downloads one of
  them over the other, and never deletes the remote copy of the one it could
  not write; it logs `name-clash` once and leaves both remote files alone. The
  same holds for a folder (`Dir/` against `dir/`). Accents are compared after
  NFC composition. On a case-sensitive vault this holds back a local deletion
  of one twin too (logged, not propagated) until one of them is renamed.
- **A name with a control character (U+0001 to U+001F) is not downloaded** where
  it would be new: Windows cannot hold it, and the app gives no new file such a
  name. It logs `bad-name` once (never for macOS's own `Icon\r`) and the remote
  file stays. A file a device already has under such a name goes on syncing.

## 5. Version history

**Open version history** is in the file tree's context menu and in a pane's
menu. The same dialog opens from **File recovery**, and from the command
*Open file recovery* for the active note.

It shows one timeline, newest first and grouped by day:

- **Local snapshots**, taken by File Recovery on this device as you edit.
- **Synced versions**, from every device, each with the name of the device
  that wrote it. A deletion is a version too. A version written under an old
  name says so.

Selecting a version shows its text. **Show changes** compares it with the file
on disk now. **Restore** puts it back as the file (click twice). What was
there is kept in File Recovery first, and the restored file syncs like any
other save. **Load more** pages through a long history.

Without a remote, the timeline holds the local snapshots alone.

### Deleted files and the sync log

The status-bar sync button opens a menu with **Sync now**, **Pause** or
**Resume**, the **Sync log** and **Deleted files**.

- **Deleted files** lists what any device deleted, as far back as the history
  goes. **Restore** brings a file back as it was just before the deletion.
- **The sync log** says what each cycle did, in your language, with one line
  per failure. Cycles in a row that did the same share a line, and so does a
  failure that repeats. Up to 500 lines are kept.

### Keeping the history bounded

Each device removes **its own** versions older than the retention period. It
does a little each cycle, so no coordination is needed. Two versions are never
removed. One is the version current on the remote. The other is a deleted
file's last version, which is what Restore brings back.

## 6. The two backends

### git

The repository is a bare clone under the app config directory, driven through
your own `git` with plumbing commands only. There is no working tree and
nothing is checked out.

- Hooks are disabled and prompts are off. Only the `https`, `ssh` and `file`
  transports are allowed. Nothing in a remote can execute, and a missing
  credential fails instead of waiting for a terminal.
- Writes are collected and pushed once per cycle. An unpushed commit is kept
  under `refs/jasper/pending` until the next start. The app can be closed at
  any moment.
- Two devices can push at once. The second push is rejected. Its writes are
  replayed on top of the first and pushed again. Every key has one writer, so
  the two never disagree about a value.
- A push or a fetch is given up on after two minutes without progress, not
  after a fixed time: the first push of a large vault can take long. An hour
  is the most one may take. Stopping sync ends one that has already run for
  two minutes; what was not pushed goes out on the next start.
- The **readable copy** keeps every synced file at its real path. That lets
  the notes be browsed on the hosting site. A file is removed from the copy
  when it is deleted.

### WebDAV

- `https://` only. `http://` is accepted on localhost alone, for a server on
  the same machine.
- Basic authentication. Digest, NTLM and OAuth are not supported.
- Every request has a timeout and every read a size cap. Redirects are not
  followed: the address is where the password goes.
- Folders are created as needed, top down. Listings are matched by path, so a
  reverse proxy that shows the share under another address still works.

## 7. What is kept where

| What | Where |
|---|---|
| Settings (`config.json`) and this device's memory of the remote (`state.json`) | `<app config>/sync/<vault id>/` |
| The bare clone (`repo/`), and a throwaway clone (`probe/`) used only to look at a remote before connecting | same folder |
| The WebDAV password | the OS keychain, as `sync.<vault id>.password` |
| The log | inside `state.json` |

None of it is in the vault. **Disconnect** forgets the remote and the
password on this device. The remote is left as it is, so the other devices
keep their files and the whole history. Removing a vault from the registry
removes its sync folder too.

**Start over from the files on disk** compares the vault and the remote again
from the beginning. It is for a sync state that seems wrong. Nothing is
deleted, and the old state file is kept beside the new one.

## 8. Differences from Obsidian Sync

| | Obsidian Sync | Jasper |
|---|---|---|
| Arbiter | Obsidian's server | None: every object has one writer |
| Remote | Obsidian | A private git repository or a WebDAV share |
| First sync with an existing remote | Merges both sides | The same |
| Merge | One diff applied onto the other text | A three-way merge. A clash is reported |
| Text before a merge | Not kept | Uploaded as a version first |
| Deletion log | Separate | A deletion is a version object |
| Empty-vault protection | Yes | Yes |
| Mass-deletion protection | No | More than 50 and more than half pauses |
| Re-sync throttle, poll, backoff | Yes | The same intervals |
| Excluded folders, per-type toggles, size limit, device name | Yes | Yes |
| Version history | Server side | Read from the devices' own objects |
| End-to-end encryption | Yes | Not yet |

## 9. Not in this version

- **End-to-end encryption.** Content is readable by the storage provider. The
  cryptography for it exists in `sync::crypto` and will be reused when it
  comes.
- **Google Drive and OneDrive as remotes.** They need OAuth client IDs to test
  against. The engine runs unchanged over any [`ObjectStore`], so each is one
  more backend.
- **Syncing `.jasper/`** settings, plugins and themes. They do not travel, on
  purpose.
- Shared vaults between people, and mobile.

## 10. Tests

- `cargo test -p jasper --features sync --all-targets` covers the primitives
  and the merge. It runs two devices on one in-memory store: edits both ways,
  concurrent edits, deletes, delete against edit, rename, the two pauses,
  dot-paths that never sync, and a vault that cannot be seen whole. It also
  runs the git backend over real local bare repositories, and the WebDAV
  backend against a server started inside the test, with the quirks real
  servers have.
- `npx playwright test sync-headless` covers the status button, its menu, the
  log, the deleted files, the settings panel and the unified history. Every
  string that comes from a remote is checked to land as text.
- **Not checked in a real build yet:** a real private repository and a real
  WebDAV share, the native confirmation dialog, and the keychain write. Run
  those in `cargo tauri dev --features sync` before relying on a release for
  them.

[`ObjectStore`]: ../src-tauri/src/sync/cloud/store.rs
