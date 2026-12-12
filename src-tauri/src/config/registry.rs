use super::types::{GlobalConfig, VaultEntry};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Add or dedup a vault by canonical path. Returns the id.
///
/// - If a registry entry already points at `canon_path`, its `ts` is bumped
///   and its existing id is returned (no duplicate created).
/// - Otherwise a fresh id is assigned and a new entry inserted.
///
/// `gen_id` is injected so tests can pass a deterministic generator.
pub fn upsert_vault_by_path(
    cfg: &mut GlobalConfig,
    canon_path: &str,
    gen_id: impl Fn() -> String,
) -> String {
    let ts = now_ms();
    if let Some(id) = cfg
        .vaults
        .iter()
        .find(|(_, e)| e.path == canon_path)
        .map(|(id, _)| id.clone())
    {
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.ts = ts;
        }
        return id;
    }
    let id = gen_id();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: canon_path.to_owned(),
            ts,
            open: false,
            temporary: false,
        },
    );
    id
}

/// Register (or reuse) a TEMPORARY vault entry for `canon_path` — the parent
/// folder of a file opened from outside every vault. An existing entry for the
/// same path (temporary or not) is reused as-is, so a real vault is never
/// downgraded to temporary. Returns the id.
pub fn upsert_temporary_vault(
    cfg: &mut GlobalConfig,
    canon_path: &str,
    gen_id: impl Fn() -> String,
) -> String {
    let existed = cfg.vaults.values().any(|e| e.path == canon_path);
    let id = upsert_vault_by_path(cfg, canon_path, gen_id);
    if !existed {
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.temporary = true;
        }
    }
    id
}

/// Drop every temporary entry (startup reconcile: a temporary vault never
/// survives a restart, even if the app crashed while it was open). Returns the
/// ids removed so the caller can delete their window-state files.
pub fn prune_temporary(cfg: &mut GlobalConfig) -> Vec<String> {
    let stale: Vec<String> = cfg
        .vaults
        .iter()
        .filter(|(_, e)| e.temporary)
        .map(|(id, _)| id.clone())
        .collect();
    for id in &stale {
        cfg.vaults.remove(id);
    }
    stale
}

/// Remove a vault by id, refusing if it is flagged open.
/// Returns `true` if removed, `false` if absent or open.
pub fn remove_vault_id(cfg: &mut GlobalConfig, id: &str) -> bool {
    match cfg.vaults.get(id) {
        Some(e) if e.open => false,
        Some(_) => {
            cfg.vaults.remove(id);
            true
        }
        None => false,
    }
}

/// Resolve a registry entry by id (preferred) or exact path. Returns the id
/// and a clone of the entry, or `None` if nothing matches.
pub fn resolve_vault(cfg: &GlobalConfig, id_or_path: &str) -> Option<(String, VaultEntry)> {
    if let Some(entry) = cfg.vaults.get(id_or_path) {
        return Some((id_or_path.to_owned(), entry.clone()));
    }
    cfg.vaults
        .iter()
        .find(|(_, e)| e.path == id_or_path)
        .map(|(id, e)| (id.clone(), e.clone()))
}

/// Prune registry entries whose path is genuinely gone (parent directory
/// exists and is reachable, but the vault entry itself is missing or not a
/// directory). When canonicalization fails because the parent is also
/// unreachable (NAS not mounted, drive asleep, cloud folder not hydrated),
/// the entry is preserved — the user can still see it in the registry and
/// explicit removal remains their decision.
///
/// Returns the ids pruned. Window-state file cleanup is the caller's job.
pub fn prune_missing(cfg: &mut GlobalConfig) -> Vec<String> {
    let stale: Vec<String> = cfg
        .vaults
        .iter()
        .filter_map(|(id, entry)| {
            let path = entry.path.trim();
            if path.is_empty() {
                return Some(id.clone());
            }
            let pb = PathBuf::from(path);
            // Only prune when we can confirm the path is genuinely gone — not
            // when the volume/mount is simply unreachable at this moment.
            let bad = match pb.canonicalize() {
                Ok(p) => !p.is_dir(), // exists but not a directory → prune
                Err(e) => {
                    // canonicalize failed. Distinguish "path deleted" (parent
                    // still reachable) from "volume unmounted" (parent also
                    // unreachable). If the parent doesn't exist either, the
                    // whole mount is likely offline — keep the entry.
                    let parent_unreachable = pb.parent().is_some_and(|parent| !parent.exists());
                    if parent_unreachable {
                        false // volume likely unmounted — keep
                    } else if e.kind() == std::io::ErrorKind::NotFound {
                        true // parent exists, path doesn't — genuinely deleted
                    } else {
                        false // I/O error (permissions, etc.) — keep
                    }
                }
            };
            if bad {
                Some(id.clone())
            } else {
                None
            }
        })
        .collect();

    for id in &stale {
        cfg.vaults.remove(id);
    }
    stale
}

// EH-0007 (orphan-partition scan, TODO.md §1): confirmed N/A, no prune needed.
// `open_floating_leaf` (commands/window.rs) builds each floating window with
// `WebviewWindowBuilder::new(...)` and never calls `.data_directory(...)`.
// Per `tauri::webview::WebviewBuilder::data_directory` (tauri 2.11.3), that
// field defaults to `None`, so every window — main or floating — shares the
// single default webview data directory. Unlike Electron's `partition`
// option (which materializes a distinct `Partitions/<name>` dir per
// `BrowserWindow`), Tauri creates no per-window storage to orphan. There is
// nothing under `<userData>/Partitions/` for a prune pass to reap.

/// True when the app should show the Starter Window (vault picker/creator)
/// on launch instead of reopening straight into a vault: the registry is
/// empty, or no entry in it is flagged `open: true`. Pure predicate so the
/// cold-start branch in `lib.rs` stays testable without a live window.
pub fn should_show_starter(cfg: &GlobalConfig) -> bool {
    cfg.vaults.is_empty() || !cfg.vaults.values().any(|e| e.open)
}

/// If the registry (`cfg.vaults`) is empty and a legacy/configured `vault_path`
/// points to a valid directory outside `install_dir`, register it and mark it
/// `open: true` so startup opens it cleanly instead of dropping into the empty
/// vault prompt. Returns `true` when `cfg` was modified.
pub fn reconcile_legacy_vault_path(
    cfg: &mut GlobalConfig,
    install_dir: Option<&Path>,
    gen_id: impl Fn() -> String,
) -> bool {
    if !cfg.vaults.is_empty() {
        return false;
    }
    let raw = cfg.vault_path.trim();
    if raw.is_empty() {
        return false;
    }
    let Ok(canonical) = PathBuf::from(raw).canonicalize() else {
        return false;
    };
    if !canonical.is_dir() {
        return false;
    }
    if let Some(install) = install_dir {
        if let Ok(install_canon) = install.canonicalize() {
            if canonical.starts_with(&install_canon) {
                return false;
            }
        }
    }
    let canon_str = canonical.to_string_lossy().into_owned();
    let id = upsert_vault_by_path(cfg, &canon_str, gen_id);
    if let Some(entry) = cfg.vaults.get_mut(&id) {
        entry.open = true;
    }
    true
}

/// Return the ids of vaults flagged `open: true` in the registry — the set
/// due for cold-start reopen. Order is unspecified (registry storage is a
/// map); the caller sorts/orders if display order matters.
pub fn vaults_due_for_reopen(cfg: &GlobalConfig) -> Vec<String> {
    cfg.vaults
        .iter()
        .filter(|(_, entry)| entry.open)
        .map(|(id, _)| id.clone())
        .collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Obsidian uses `Math.random()` (`ct(16)`); we don't pull a RNG crate, so we
/// fold several entropy sources through SHA-256 (already a dependency) and
/// take the first 16 hex nibbles. This is an identifier, not a secret — the
/// goal is collision resistance, which counter + nanos + pid + thread provides
/// comfortably. The hash gives uniform hex distribution.
pub fn new_vault_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tid = thread_id_u64();

    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(pid.to_le_bytes());
    hasher.update(seq.to_le_bytes());
    hasher.update(tid.to_le_bytes());
    let digest = hasher.finalize();
    // 8 bytes -> 16 hex chars.
    let bytes: [u8; 8] = digest[..8].try_into().expect("sha256 yields >=8 bytes");
    format!("{:016x}", u64::from_be_bytes(bytes))
}

/// Best-effort stable thread discriminator for entropy. Falls back to 0 where
/// `Thread::id` cannot be hashed (it can't be inspected directly in stable
/// Rust, so we use the pointer-ish Debug form hashed through FNV).
fn thread_id_u64() -> u64 {
    let s = format!("{:?}", std::thread::current().id());
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
