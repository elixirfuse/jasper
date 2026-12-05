//! `import_dropped_path`: copy a file/folder dropped from the OS into the vault.
//! The core (walk, caps, dedupe, symlink skip) lives in [`crate::folder_import`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::State;

use super::helpers::{clone_root, record_write, run_mutation};
use crate::folder_import::{self, ImportReport, DEFAULT_IMPORT_LIMITS};
use crate::{AppState, VaultError};

/// Import `src` (absolute path from a Tauri drag-drop event) into vault folder
/// `dest` (`""` = root). `src` must have been delivered by a real OS drop in
/// the last two minutes (see [`take_dropped`]), so a webview
/// script cannot pull arbitrary local files into the vault.
///
/// Each write is its own serialized mutation (not one giant job) so a large
/// import can't trip the worker's 60s watchdog or starve editor saves. The
/// echo-suppression entry is recorded BEFORE each mutation (CLAUDE.md rule).
#[tauri::command]
pub fn import_dropped_path(
    src: String,
    dest: String,
    state: State<AppState>,
) -> Result<ImportReport, VaultError> {
    let src = PathBuf::from(src);
    if !src.is_absolute() || !take_dropped(&src) {
        return Err(VaultError::InvalidPath(
            "import source was not delivered by an OS drop".into(),
        ));
    }
    let root = clone_root(&state)?;
    let mut exec = |op: folder_import::ExecOp| {
        record_write(&state, op.rel());
        let r = root.clone();
        run_mutation(&state, move || op.apply(&r))
    };
    let report = folder_import::import_path(&root, &src, &dest, &DEFAULT_IMPORT_LIMITS, &mut exec)?;
    // Index imported notes once (O(N) index + one link recompute), since their
    // own watcher events were echo-suppressed above.
    let still_same_vault = state.vault_root().as_deref() == Some(root.as_path());
    if still_same_vault {
        let cache = Arc::clone(&state.cache);
        let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
        let mut any = false;
        for rel in &report.written {
            if rel.ends_with(".md") || rel.ends_with(".canvas") {
                let _ = c.index_path_no_recompute(&root, rel);
                any = true;
            }
        }
        if any {
            c.recompute_links();
        }
    }
    Ok(report)
}

// ── Drop allowlist ───────────────────────────────────────

/// How long a dropped path stays importable after the OS drop event.
const DROP_TTL: Duration = Duration::from_secs(120);
static DROPPED: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());

/// Record paths delivered by an OS drag-drop event (called from the window
/// event hook). Bounded: stale entries are pruned on every call.
pub fn record_dropped(paths: &[PathBuf]) {
    let mut g = DROPPED.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    g.retain(|(_, t)| now.duration_since(*t) < DROP_TTL);
    for p in paths.iter().take(256) {
        g.push((p.clone(), now));
    }
}

/// Consume `src` from the drop allowlist. True only if the OS delivered it in a
/// drop within [`DROP_TTL`]. One import per drop.
pub fn take_dropped(src: &Path) -> bool {
    let mut g = DROPPED.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    g.retain(|(_, t)| now.duration_since(*t) < DROP_TTL);
    match g.iter().position(|(p, _)| p == src) {
        Some(i) => {
            g.remove(i);
            true
        }
        None => false,
    }
}
