//! The decision for one path, given three things: the base (the remote state
//! this device last agreed on), the file on disk, and the remote's newest
//! version. Comparing them is the whole of Obsidian's client-side sync; the
//! rules below are its, with the differences spelled out where they exist.
//!
//! Planning reads as little as it can. A file whose size and modification
//! time still match the base is known to be unchanged without being opened,
//! and content is hashed only where the decision actually depends on it.

use std::collections::{BTreeMap, BTreeSet};

use jasper_core::security::validate_new_name;

use super::io::{IoError, LocalStat, VaultIo};
use super::keys::{case_key, is_markdown, throttle_secs, SyncFilter};
use super::object::hash_hex;
use super::remote::{RemoteEntry, RemoteView};
use super::state::{BaseEntry, Origin};

/// A file modified this recently is left alone: it is probably still being
/// written, and half a file must never become a version.
pub const FLUX_WINDOW_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Local {
    Missing,
    /// Same size and modification time as when it was last synced.
    Unchanged,
    /// Different from the base, or never synced. `hash` is set only when
    /// planning had to read the file.
    Changed {
        stat: LocalStat,
        hash: Option<String>,
    },
    /// Changed again right after a sync; waits for the per-file throttle.
    Held,
    InFlux,
    TooLarge {
        size: u64,
    },
    /// Could not be read: permissions, a broken link, or gone mid-scan.
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// Disk and remote already hold the same thing, reached without this
    /// device: nothing to transfer, but the base must say so. A base left at
    /// the earlier version makes a later deletion here look like "deleted
    /// here, edited there", which brings the file back.
    Agree,
    /// The remote changed and the local file did not: take the remote version.
    Download,
    /// Deleted on another device and untouched here.
    DeleteLocal,
    Upload {
        prev: Option<String>,
        prev_path: Option<String>,
    },
    /// Deleted here: tell the other devices.
    Tombstone {
        prev: String,
    },
    /// Both changed and it is Markdown: three-way merge against `base`, the
    /// version both started from.
    Merge {
        base: Origin,
    },
    /// Both changed with nothing to merge against, or not Markdown.
    BothChanged,
    /// Left alone: `with`, a file that stays on this device, has the same
    /// name apart from letter case. On a case-insensitive disk (macOS,
    /// Windows) writing this path overwrites `with`, and the next scan then
    /// reads `with`'s twin as deleted and tombstones it on every device.
    NameClash {
        with: String,
    },
    /// Left alone: downloading it would make a file or folder with a name the
    /// app gives to no new file (`security::validate_new_name`).
    BadName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub path: String,
    pub local: Local,
    pub action: Action,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Planned>,
    /// Some file was still being written or throttled: look again shortly.
    pub retry_soon: bool,
}

pub fn classify(
    stat: Option<&LocalStat>,
    base: Option<&BaseEntry>,
    max_bytes: u64,
    now_ms: u64,
    forced: bool,
) -> Local {
    // Synced a moment ago and changed again: hold it until the throttle ends.
    // A time in the future is from before the clock was set back, not recent.
    let throttled = |size: u64| {
        !forced
            && base.is_some_and(|b| {
                b.synced_ms <= now_ms && now_ms - b.synced_ms < throttle_secs(size) * 1000
            })
    };
    let Some(stat) = stat else {
        return match base {
            Some(b) if !b.deleted && throttled(b.lsize) => Local::Held,
            _ => Local::Missing,
        };
    };
    if base.is_some_and(|b| !b.deleted && b.lsize == stat.size && b.lmtime == stat.mtime_ms) {
        return Local::Unchanged;
    }
    if stat.size > max_bytes {
        Local::TooLarge { size: stat.size }
    } else if stat.mtime_ms <= now_ms && now_ms - stat.mtime_ms < FLUX_WINDOW_MS {
        // A modification time in the future (a fast clock on another
        // machine) is not "being written now".
        Local::InFlux
    } else if throttled(stat.size) {
        Local::Held
    } else {
        Local::Changed {
            stat: stat.clone(),
            hash: None,
        }
    }
}

pub fn decide(
    path: &str,
    local: &Local,
    base: Option<&BaseEntry>,
    remote: Option<&RemoteEntry>,
) -> Action {
    use Action::*;
    let base_id = base.map(|b| b.id.clone());
    let remote_changed = remote.map(|r| r.id.as_str()) != base.map(|b| b.id.as_str());

    if !remote_changed {
        return match local {
            Local::Unchanged => Nothing,
            Local::Missing => match base {
                Some(b) if !b.deleted => Tombstone { prev: b.id.clone() },
                _ => Nothing,
            },
            Local::Changed { .. } => Upload {
                prev: base_id,
                prev_path: None,
            },
            _ => Nothing,
        };
    }
    let Some(remote) = remote else {
        // The remote holds nothing for this path and this device has a copy:
        // the copy is all there is, so put it back.
        return match local {
            Local::Changed { .. } | Local::Unchanged => Upload {
                prev: None,
                prev_path: None,
            },
            _ => Nothing,
        };
    };
    if remote.deleted {
        return match local {
            // Deleted elsewhere but edited here since: the edit survives.
            Local::Changed { .. } => Upload {
                prev: Some(remote.id.clone()),
                prev_path: None,
            },
            Local::Unchanged => DeleteLocal,
            // Deleted on both sides. A base that still lists the file would
            // take it for untouched, and delete it, when it is put back from
            // a trash or a backup with the size and time it had.
            Local::Missing if base.is_some_and(|b| !b.deleted) => Agree,
            _ => Nothing,
        };
    }
    match local {
        // Untouched here, or deleted here while it was edited there: the
        // remote version wins and a deletion never outranks an edit.
        Local::Unchanged | Local::Missing => Download,
        Local::Changed {
            hash: Some(hash), ..
        } if *hash == remote.hash => Agree,
        Local::Changed { .. } if is_markdown(path) && base.is_some_and(|b| !b.deleted) => {
            let b = base.unwrap_or_else(|| unreachable!("guarded by the arm"));
            Merge {
                base: Origin {
                    id: b.id.clone(),
                    dev: b.dev.clone(),
                    hash: b.hash.clone(),
                },
            }
        }
        Local::Changed { .. } => BothChanged,
        _ => Nothing,
    }
}

/// Hash a file, or report why it could not be read.
fn hash_of(io: &dyn VaultIo, path: &str, max_bytes: u64) -> Result<String, String> {
    match io.read(path, max_bytes) {
        Ok(bytes) => Ok(hash_hex(&bytes)),
        Err(IoError::TooLarge) => Err("larger than the size limit".into()),
        Err(IoError::NotFound) => Err("gone".into()),
        Err(IoError::Io(e)) => Err(e),
    }
}

/// What a plan is built from.
pub struct PlanInput<'a> {
    pub io: &'a dyn VaultIo,
    pub filter: &'a SyncFilter,
    /// The remote state this device last agreed on, per path.
    pub base: &'a BTreeMap<String, BaseEntry>,
    pub remote: &'a RemoteView,
    /// The vault as the scan just saw it.
    pub scan: &'a [LocalStat],
    pub max_bytes: u64,
    pub now_ms: u64,
    /// A sync the user asked for by name skips the per-file throttle.
    pub forced: bool,
}

pub fn build(input: &PlanInput) -> Plan {
    let PlanInput {
        io,
        filter,
        base,
        remote,
        scan,
        max_bytes,
        now_ms,
        forced,
    } = *input;
    let on_disk: BTreeMap<&str, &LocalStat> = scan.iter().map(|s| (s.rel.as_str(), s)).collect();
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    paths.extend(on_disk.keys().copied());
    paths.extend(base.keys().map(String::as_str));
    paths.extend(remote.entries.keys().map(String::as_str));

    let mut plan = Plan::default();
    for path in paths {
        // A path the filter no longer lets through is frozen: never read,
        // never planned, and its base entry stays so other devices keep theirs.
        if !filter.allows(path) {
            continue;
        }
        let base = base.get(path);
        let remote = remote.entries.get(path);
        let mut local = classify(on_disk.get(path).copied(), base, max_bytes, now_ms, forced);
        let mut action = decide(path, &local, base, remote);

        // Two devices changed the same file. Reading it settles whether both
        // wrote the same text.
        let contested = remote.is_some_and(|r| !r.deleted)
            && remote.map(|r| r.id.as_str()) != base.map(|b| b.id.as_str());
        if contested {
            if let Local::Changed { stat, hash: None } = local {
                match hash_of(io, path, max_bytes) {
                    Ok(hash) => {
                        if remote.is_some_and(|r| r.hash == hash) {
                            action = Action::Agree;
                        }
                        local = Local::Changed {
                            stat,
                            hash: Some(hash),
                        };
                    }
                    Err(why) => {
                        local = Local::Unreadable(why);
                        action = Action::Nothing;
                    }
                }
            }
        }
        plan.retry_soon |= matches!(local, Local::Held | Local::InFlux);
        plan.items.push(Planned {
            path: path.to_owned(),
            local,
            action,
        });
    }
    hold_renames(input, &on_disk, &mut plan);
    follow_renames(io, base, &mut plan, max_bytes);
    refuse_bad_names(&on_disk, &mut plan);
    guard_case_twins(&on_disk, remote, &mut plan);
    plan
}

/// Every folder prefix of `path`, then `path` itself: `Dir/x.md` collides
/// with `dir/y.md` through the folder.
fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(move |(i, _)| &path[..i])
        .chain(std::iter::once(path))
}

/// Only names that would be new here count: a file this device has already, and
/// a new one in a folder it has, sync as before.
fn refuse_bad_names(on_disk: &BTreeMap<&str, &LocalStat>, plan: &mut Plan) {
    let here = |path: &str| {
        on_disk.keys().any(|file| {
            file.strip_prefix(path)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    for item in &mut plan.items {
        if item.action == Action::Download
            && prefixes(&item.path).any(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                validate_new_name(name.as_ref()).is_err() && !here(path)
            })
        {
            item.action = Action::BadName;
        }
    }
}

/// Turn a download or a tombstone into `NameClash` where it would create,
/// or report as gone, a path whose case twin stays on disk.
fn guard_case_twins(on_disk: &BTreeMap<&str, &LocalStat>, remote: &RemoteView, plan: &mut Plan) {
    // What will exist after the plan, keyed by case: files on disk that are
    // not about to be deleted, and the folders above them.
    let mut kept: BTreeMap<String, String> = BTreeMap::new();
    let keep = |kept: &mut BTreeMap<String, String>, path: &str| {
        for p in prefixes(path) {
            kept.entry(case_key(p)).or_insert_with(|| p.to_owned());
        }
    };
    for item in &plan.items {
        if on_disk.contains_key(item.path.as_str()) && item.action != Action::DeleteLocal {
            keep(&mut kept, &item.path);
        }
    }
    let twin_of = |kept: &BTreeMap<String, String>, path: &str| {
        prefixes(path).find_map(|p| kept.get(&case_key(p)).filter(|k| *k != p).cloned())
    };
    for item in &mut plan.items {
        if on_disk.contains_key(item.path.as_str()) {
            continue;
        }
        match item.action {
            Action::Download => match twin_of(&kept, &item.path) {
                Some(with) => item.action = Action::NameClash { with },
                None => keep(&mut kept, &item.path),
            },
            // "Gone here" while a twin that the remote also holds sits on
            // disk: most likely the twin hid it, so do not delete it everywhere.
            Action::Tombstone { .. } => {
                if let Some(with) = twin_of(&kept, &item.path) {
                    if remote.entries.get(&with).is_some_and(|r| !r.deleted) {
                        item.action = Action::NameClash { with };
                    }
                }
            }
            _ => {}
        }
    }
}

/// A file that is gone right after it was synced is held for a moment, and a
/// file that looks like its new name waits with it. Going out alone it would
/// have no link to the old name, and after a rename that changes only letter
/// case the old name could never be deleted any more: by then it has a live
/// twin ([`guard_case_twins`]).
fn hold_renames(input: &PlanInput, on_disk: &BTreeMap<&str, &LocalStat>, plan: &mut Plan) {
    let mut names = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    let empty = hash_hex(b"");
    for item in &plan.items {
        // `Held` is also said of a file that is there.
        if item.local != Local::Held || on_disk.contains_key(item.path.as_str()) {
            continue;
        }
        names.insert(case_key(&item.path));
        if let Some(base) = input.base.get(&item.path).filter(|b| b.hash != empty) {
            hashes.insert(base.hash.as_str());
        }
    }
    if names.is_empty() {
        return;
    }
    for item in &mut plan.items {
        let Action::Upload { prev, .. } = &item.action else {
            continue;
        };
        // An edit of a file synced under this very name is not a rename.
        if input.base.get(&item.path).is_some_and(|b| !b.deleted) {
            continue;
        }
        let waits = names.contains(&case_key(&item.path))
            || (prev.is_none()
                && hash_of(input.io, &item.path, input.max_bytes)
                    .is_ok_and(|hash| hashes.contains(hash.as_str())));
        if waits {
            item.action = Action::Nothing;
            plan.retry_soon = true;
        }
    }
}

/// A rename on this device reaches the engine as one file gone and another
/// appeared. When the new file has exactly the content the old one was last
/// synced with, the two are linked, so the file's history follows it.
fn follow_renames(
    io: &dyn VaultIo,
    base: &BTreeMap<String, BaseEntry>,
    plan: &mut Plan,
    max_bytes: u64,
) {
    let vanished: Vec<(String, String)> = plan
        .items
        .iter()
        .filter_map(|item| match (&item.action, base.get(&item.path)) {
            (Action::Tombstone { .. }, Some(b)) if !b.deleted && !b.hash.is_empty() => {
                Some((b.hash.clone(), item.path.clone()))
            }
            _ => None,
        })
        .collect();
    if vanished.is_empty() {
        return;
    }
    let mut by_hash: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (hash, path) in &vanished {
        by_hash.entry(hash).or_default().push(path);
    }
    for item in &mut plan.items {
        let Action::Upload {
            prev: None,
            prev_path: None,
        } = &item.action
        else {
            continue;
        };
        let Local::Changed { stat, .. } = &item.local else {
            continue;
        };
        let stat = stat.clone();
        let hash = match hash_of(io, &item.path, max_bytes) {
            Ok(hash) if hash == hash_hex(b"") => continue,
            Ok(hash) => hash,
            Err(why) => {
                item.local = Local::Unreadable(why);
                item.action = Action::Nothing;
                continue;
            }
        };
        item.local = Local::Changed {
            stat,
            hash: Some(hash.clone()),
        };
        if let Some(old) = by_hash.get_mut(hash.as_str()).and_then(|v| v.pop()) {
            let prev = base.get(old).map(|b| b.id.clone());
            item.action = Action::Upload {
                prev,
                prev_path: Some((*old).to_owned()),
            };
        }
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plan_case_tests.rs"]
mod case_tests;
