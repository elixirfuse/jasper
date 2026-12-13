use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use notify_debouncer_full::{
    new_debouncer, notify::RecursiveMode, notify::Watcher, DebounceEventResult,
};
use serde::Serialize;
use tauri::AppHandle;
#[cfg(feature = "sync")]
use tauri::Manager;

use crate::hotkeys;
use crate::metadata::MetadataCache;
use crate::vault_config;
use crate::workspace;

/// The duration window during which local file writes are ignored (echo filtering).
pub const ECHO_WINDOW: Duration = Duration::from_secs(2);

/// Above this many `.md` events in a single debounced batch, do ONE full cache
/// rebuild under a single lock instead of N per-file index cycles (a git
/// checkout / sync client can dump hundreds of writes at once). See the #9 fix
/// in the callback.
const WATCHER_REBUILD_THRESHOLD: usize = 200;

/// One entry of the `vault://changed-batch` payload (a JSON array of these,
/// emitted once per debounced batch).
#[derive(Debug, Clone, Serialize)]
pub struct FsChangedPayload {
    /// The event kind: "created" | "modified" | "removed" | "renamed" | "other"
    pub kind: &'static str,
    /// Forward-slashed relative path to the file/folder from the vault root.
    pub rel_path: String,
}

/// Payload emitted to the frontend when a per-vault config file changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultConfigChangedPayload {
    /// The re-merged config map (appearance + app, app winning).
    pub config: serde_json::Map<String, serde_json::Value>,
}

/// Payload emitted to the frontend when `.jasper/hotkeys.json` changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultHotkeysChangedPayload {
    /// The re-merged hotkey map (defaults + overrides, overrides winning).
    pub hotkeys: serde_json::Value,
}

/// Payload emitted to the frontend when `.jasper/workspace.json` changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultWorkspaceChangedPayload {
    /// The freshly loaded workspace document.
    pub workspace: serde_json::Value,
}

/// Payload emitted to the frontend when a plugin's `data.json` changes on disk.
#[derive(Debug, Clone, Serialize)]
pub struct PluginDataChangedPayload {
    pub plugin_id: String,
}

/// Debouncer type returned by the watcher.
pub type WatcherHandle = notify_debouncer_full::Debouncer<
    notify_debouncer_full::notify::RecommendedWatcher,
    notify_debouncer_full::FileIdMap,
>;

/// Spawn (or re-spawn) a debounced watcher for `root`.
// One Arc per hot-reloadable piece of AppState; a bundling struct would only
// be built at the single call site in `open_vault_root`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_vault_watcher(
    root: PathBuf,
    app: AppHandle,
    owner: String,
    recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    cache: Arc<RwLock<MetadataCache>>,
    active_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    pending_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    active_workspace: Arc<Mutex<workspace::WorkspaceState>>,
    active_types: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    file_index: Arc<jasper_core::file_index::FileIndex>,
) -> Option<WatcherHandle> {
    let root_for_cb = Arc::new(root.clone());
    let mut debouncer = match new_debouncer(
        Duration::from_millis(400),
        None,
        move |res: DebounceEventResult| {
            let events = match res {
                Ok(evs) => evs,
                Err(errs) => {
                    eprintln!("[watcher] debounce error(s): {:?}", errs);
                    return;
                }
            };
            let now = Instant::now();
            // Prune stale echo entries once per batch.
            {
                let mut rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                rw.retain(|(_, t)| now.duration_since(*t) < ECHO_WINDOW);
            }
            let mut raw_batch: Vec<(&'static str, String)> = Vec::new();
            let mut config_dirty = false;
            let mut hotkeys_dirty = false;
            let mut workspace_dirty = false;
            let mut types_dirty = false;
            let mut themes_dirty = false;
            let mut snippets_dirty = false;
            let mut plugin_data_dirty: Vec<(String, String)> = Vec::new();
            for ev in events {
                use notify_debouncer_full::notify::event::ModifyKind;
                use notify_debouncer_full::notify::EventKind;
                let kind: &'static str = match ev.kind {
                    EventKind::Create(_) => "created",
                    // #29: Match renames explicitly — they were falling into the
                    // generic Modify(_) arm and surfacing as "modified", which
                    // contradicted FsChangedPayload's documented "renamed" kind.
                    EventKind::Modify(ModifyKind::Name(_)) => "renamed",
                    EventKind::Modify(_) => "modified",
                    EventKind::Remove(_) => "removed",
                    EventKind::Access(_) => continue,
                    _ => "other",
                };
                for path in &ev.paths {
                    let rel_path = match path.strip_prefix(&*root_for_cb) {
                        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
                        Err(_) => continue,
                    };
                    if rel_path == ".jasper/hotkeys.json" {
                        hotkeys_dirty = true;
                    } else if rel_path == ".jasper/workspace.json" {
                        workspace_dirty = true;
                    } else if rel_path == TYPES_REL {
                        types_dirty = true;
                    } else if rel_path.starts_with(".jasper/themes/") {
                        // Community theme add/edit/remove. Handled here in the
                        // pre-filter because filter_watcher_batch drops every
                        // `.`-prefixed path, so a `.jasper/themes/` event is
                        // invisible to the generic batch path below.
                        themes_dirty = true;
                    } else if rel_path.starts_with(".jasper/snippets/")
                        || rel_path == ".jasper/snippets.json"
                    {
                        // CSS snippet add/edit/remove or a synced enable-state
                        // change. Same pre-filter rationale as themes above.
                        snippets_dirty = true;
                    } else if let Some(pid) = plugin_data_id(&rel_path) {
                        plugin_data_dirty.push((pid.to_owned(), rel_path));
                    } else if is_config_file(&rel_path) {
                        config_dirty = true;
                    } else {
                        raw_batch.push((kind, rel_path));
                    }
                }
            }
            if config_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                    rw.iter()
                        .any(|(p, t)| is_config_file(p) && now.duration_since(*t) < ECHO_WINDOW)
                };
                if !is_echo {
                    match vault_config::load(&root_for_cb) {
                        Ok(mut merged) => {
                            {
                                // Lock order: active, then pending. Unsaved
                                // local edits win per key; see pending_config.
                                let mut ac =
                                    active_config.lock().unwrap_or_else(|e| e.into_inner());
                                let pending =
                                    pending_config.lock().unwrap_or_else(|e| e.into_inner());
                                crate::pending_config::overlay(&mut merged, &pending);
                                *ac = merged.clone();
                            }
                            let payload = VaultConfigChangedPayload { config: merged };
                            if let Err(e) = crate::session::emit_to_session(
                                &app,
                                &owner,
                                "vault://config-changed",
                                &payload,
                            ) {
                                eprintln!("[watcher] config-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] config reload failed: {e:?}");
                        }
                    }
                }
            }
            if hotkeys_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                    rw.iter().any(|(p, t)| {
                        p == ".jasper/hotkeys.json" && now.duration_since(*t) < ECHO_WINDOW
                    })
                };
                if !is_echo {
                    match hotkeys::load(&root_for_cb) {
                        Ok(merged) => {
                            let value = hotkeys::to_value(&merged);
                            {
                                let mut hk =
                                    active_hotkeys.lock().unwrap_or_else(|e| e.into_inner());
                                *hk = merged;
                            }
                            let payload = VaultHotkeysChangedPayload { hotkeys: value };
                            if let Err(e) = crate::session::emit_to_session(
                                &app,
                                &owner,
                                "vault://hotkeys-changed",
                                &payload,
                            ) {
                                eprintln!("[watcher] hotkeys-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] hotkeys reload failed: {e:?}");
                        }
                    }
                }
            }
            if workspace_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                    rw.iter().any(|(p, t)| {
                        p == ".jasper/workspace.json" && now.duration_since(*t) < ECHO_WINDOW
                    })
                };
                if !is_echo {
                    match workspace::load(&root_for_cb) {
                        Ok(loaded) => {
                            let value = workspace::to_value(&loaded);
                            {
                                let mut ws =
                                    active_workspace.lock().unwrap_or_else(|e| e.into_inner());
                                *ws = loaded;
                            }
                            let payload = VaultWorkspaceChangedPayload { workspace: value };
                            if let Err(e) = crate::session::emit_to_session(
                                &app,
                                &owner,
                                "vault://workspace-changed",
                                &payload,
                            ) {
                                eprintln!("[watcher] workspace-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] workspace reload failed: {e:?}");
                        }
                    }
                }
            }
            if types_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                    rw.iter()
                        .any(|(p, t)| p == TYPES_REL && now.duration_since(*t) < ECHO_WINDOW)
                };
                // Without this reload a synced types.json change is lost: the
                // stale in-memory registry gets written back on the next
                // save_types_config. No event: the properties panel re-fetches
                // load_types_config on every render.
                if !is_echo {
                    reload_types_config(&root_for_cb, &active_types);
                }
            }
            if themes_dirty {
                // No echo suppression: the backend never writes theme files
                // (only the user / editor does), so a re-emit is always a real
                // external change. The frontend re-scans + re-applies. Payload
                // is empty — the frontend calls list_themes itself.
                if let Err(e) =
                    crate::session::emit_to_session(&app, &owner, "vault://themes-changed", ())
                {
                    eprintln!("[watcher] themes-changed emit error: {:?}", e);
                }
            }
            if snippets_dirty {
                // Every window re-lists and re-applies (idempotent), which is
                // also how floating pop-outs stay in sync with the main window.
                if let Err(e) =
                    crate::session::emit_to_session(&app, &owner, "vault://snippets-changed", ())
                {
                    eprintln!("[watcher] snippets-changed emit error: {:?}", e);
                }
            }
            if !plugin_data_dirty.is_empty() {
                let mut seen_pids = std::collections::HashSet::new();
                for (plugin_id, rel) in plugin_data_dirty {
                    if !seen_pids.insert(plugin_id.clone()) {
                        continue;
                    }
                    let is_echo = {
                        let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
                        rw.iter()
                            .any(|(p, t)| p == &rel && now.duration_since(*t) < ECHO_WINDOW)
                    };
                    if !is_echo {
                        let payload = PluginDataChangedPayload { plugin_id };
                        if let Err(e) = crate::session::emit_to_session(
                            &app,
                            &owner,
                            "vault://plugin-data-changed",
                            &payload,
                        ) {
                            eprintln!("[watcher] plugin-data-changed emit error: {:?}", e);
                        }
                    }
                }
            }
            // Before echo filtering on purpose: the app's own creates/renames
            // are suppressed from `to_emit` but still change the file set.
            file_index.apply_batch(
                &root_for_cb,
                raw_batch.iter().map(|(k, p)| (*k, p.as_str())),
            );
            // Before echo filtering too: a change the app itself made is
            // still one for sync to look at.
            #[cfg(feature = "sync")]
            if !raw_batch.is_empty() {
                if let Some(state) = app.try_state::<crate::AppState>() {
                    if let Some(session) = state.existing_session(&owner) {
                        session.sync.changed(
                            &raw_batch
                                .iter()
                                .map(|(_, p)| p.as_str())
                                .collect::<Vec<_>>(),
                        );
                    }
                }
            }
            let rw = recently_written.lock().unwrap_or_else(|e| e.into_inner());
            let mut to_emit = filter_watcher_batch(&raw_batch, &rw, now);
            drop(rw);
            revive_external_edits(&root_for_cb, &cache, &raw_batch, &mut to_emit);

            // #9: a bulk external change (git checkout, sync client writing
            // hundreds of files) can flood one batch. Reindexing file-by-file
            // serializes N lock+read cycles against every backlinks/graph/bases
            // command; above a threshold do ONE full rebuild under a single lock.
            // ponytail: fixed threshold; make adaptive only if bulk-change latency shows up.
            let md_count = to_emit.iter().filter(|(_, p)| p.ends_with(".md")).count();
            if md_count > WATCHER_REBUILD_THRESHOLD {
                // #8: catch_unwind so a parse panic on one attacker-written file
                // can't unwind out of the debouncer callback and silently kill
                // watching for the rest of the session.
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match MetadataCache::build(&root_for_cb) {
                        Ok(fresh) => {
                            *cache.write().unwrap_or_else(|e| e.into_inner()) = fresh;
                        }
                        Err(e) => eprintln!("[watcher] bulk cache rebuild failed: {e:?}"),
                    }
                }));
                if res.is_err() {
                    eprintln!("[watcher] panic during bulk cache rebuild; watcher stays alive");
                }
            } else {
                for (kind, rel_path) in &to_emit {
                    if !rel_path.ends_with(".md") && !rel_path.ends_with(".canvas") {
                        continue;
                    }
                    // #8: same catch_unwind guard — a panic in index_path/parse
                    // (deep nesting, etc. on a synced/attacker-written file) must
                    // not unwind out of this callback and kill file watching.
                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
                        match *kind {
                            "removed" => c.remove_path(rel_path),
                            "created" | "modified" => {
                                if let Err(e) = c.index_path(&root_for_cb, rel_path) {
                                    eprintln!(
                                        "[watcher] cache reindex of {rel_path} failed: {e:?}"
                                    );
                                }
                            }
                            _ => {}
                        }
                    }));
                    if res.is_err() {
                        eprintln!("[watcher] panic reindexing {rel_path}; watcher stays alive");
                    }
                }
            }

            // ONE event per debounced batch, regardless of which reindex path
            // ran. Per-file events made the frontend re-read and re-render the
            // whole tree once per file (a 500-file checkout = 500 reloads).
            let batch = build_change_batch(&to_emit);
            if !batch.is_empty() {
                if let Err(e) =
                    crate::session::emit_to_session(&app, &owner, "vault://changed-batch", &batch)
                {
                    eprintln!("[watcher] emit error: {:?}", e);
                }
            }
        },
    ) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[watcher] failed to create debouncer: {:?}", e);
            return None;
        }
    };

    if let Err(e) = debouncer.watcher().watch(&root, RecursiveMode::Recursive) {
        eprintln!("[watcher] failed to watch {:?}: {:?}", root, e);
        return None;
    }
    Some(debouncer)
}

/// Vault-relative path of the property-type registry (`types_config`).
const TYPES_REL: &str = ".jasper/types.json";

/// Replace the in-memory types registry with what is on disk. A read/parse
/// failure keeps the current registry (a half-synced file must not wipe it).
pub(crate) fn reload_types_config(
    root: &std::path::Path,
    active_types: &Mutex<serde_json::Map<String, serde_json::Value>>,
) {
    match crate::types_config::load(root) {
        Ok(fresh) => *active_types.lock().unwrap_or_else(|e| e.into_inner()) = fresh,
        Err(e) => eprintln!("[watcher] types.json reload failed: {e:?}"),
    }
}

/// Extract `<id>` when `rel` is `.jasper/plugins/<id>/data.json` (single segment).
pub fn plugin_data_id(rel: &str) -> Option<&str> {
    let rest = rel.strip_prefix(".jasper/plugins/")?;
    let id = rest.strip_suffix("/data.json")?;
    (!id.is_empty() && !id.contains('/')).then_some(id)
}

/// Check if the given relative path matches a known vault configuration file.
pub fn is_config_file(rel: &str) -> bool {
    matches!(rel, ".jasper/app.json" | ".jasper/appearance.json")
}

/// Build the `vault://changed-batch` payload from the echo-filtered batch,
/// preserving event order (the frontend applies them in sequence).
pub fn build_change_batch(to_emit: &[(&'static str, String)]) -> Vec<FsChangedPayload> {
    to_emit
        .iter()
        .map(|(kind, rel_path)| FsChangedPayload {
            kind,
            rel_path: rel_path.clone(),
        })
        .collect()
}

/// Echo suppression is time-based, so an outside edit landing within
/// [`ECHO_WINDOW`] of our own write to the same file looks like an echo. Our
/// writes reindex the cache themselves, so a suppressed note whose disk content
/// differs from the cached fingerprint was changed by someone else.
fn revive_external_edits<'a>(
    root: &std::path::Path,
    cache: &RwLock<MetadataCache>,
    batch: &[(&'a str, String)],
    to_emit: &mut Vec<(&'a str, String)>,
) {
    for (_, rel) in batch {
        if !(rel.ends_with(".md") || rel.ends_with(".canvas"))
            || rel.split('/').any(|seg| seg.starts_with('.'))
            || to_emit.iter().any(|(_, p)| p == rel)
            // Deletions and rename sources are left suppressed: the app's
            // own rename re-keys the cache only after the rewrite finishes.
            || !root.join(rel).is_file()
        {
            continue;
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
            let before = c.content_hash(rel).map(str::to_owned);
            before.is_some()
                && c.index_path(root, rel).is_ok()
                && c.content_hash(rel) != before.as_deref()
        }));
        if res.unwrap_or(false) {
            to_emit.push(("modified", rel.clone()));
        }
    }
}

/// Filter a batch of filesystem events, skipping hidden files and echo writes.
pub fn filter_watcher_batch<'a>(
    batch: &[(&'a str, String)],
    recently_written: &[(String, Instant)],
    now: Instant,
) -> Vec<(&'a str, String)> {
    batch
        .iter()
        .filter(|(_, rel_path)| {
            let hidden = rel_path.split('/').any(|seg| seg.starts_with('.'));
            if hidden {
                return false;
            }
            let is_echo = recently_written
                .iter()
                .any(|(p, t)| p == rel_path && now.duration_since(*t) < ECHO_WINDOW);
            !is_echo
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map, Value};

    fn put_types(root: &std::path::Path, body: &str) {
        std::fs::create_dir_all(root.join(".jasper")).unwrap();
        std::fs::write(root.join(TYPES_REL), body).unwrap();
    }

    #[test]
    fn reload_types_config_adopts_external_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut stale = Map::new();
        stale.insert("due".into(), json!("text"));
        let active = Mutex::new(stale);
        put_types(dir.path(), r#"{"types":{"due":"date","tags":"tags"}}"#);
        reload_types_config(dir.path(), &active);
        let got = active.lock().unwrap();
        assert_eq!(got.get("due"), Some(&Value::from("date")));
        assert_eq!(got.get("tags"), Some(&Value::from("tags")));
    }

    #[test]
    fn build_change_batch_is_one_ordered_array() {
        assert!(build_change_batch(&[]).is_empty());
        let to_emit = vec![
            ("created", "a.md".to_string()),
            ("removed", "dir/b.md".to_string()),
            ("renamed", "c.canvas".to_string()),
        ];
        let v = serde_json::to_value(build_change_batch(&to_emit)).unwrap();
        assert_eq!(
            v,
            json!([
                {"kind": "created", "rel_path": "a.md"},
                {"kind": "removed", "rel_path": "dir/b.md"},
                {"kind": "renamed", "rel_path": "c.canvas"},
            ])
        );
    }

    #[test]
    fn reload_types_config_keeps_registry_on_parse_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut current = Map::new();
        current.insert("due".into(), json!("date"));
        let active = Mutex::new(current.clone());
        put_types(dir.path(), "{not json");
        reload_types_config(dir.path(), &active);
        assert_eq!(*active.lock().unwrap(), current);
    }

    #[test]
    fn plugin_data_id_matches_only_direct_plugin_data_json() {
        assert_eq!(
            plugin_data_id(".jasper/plugins/reading-time/data.json"),
            Some("reading-time")
        );
        assert_eq!(plugin_data_id(".jasper/plugins/a/b/data.json"), None);
        assert_eq!(plugin_data_id(".jasper/plugins//data.json"), None);
        assert_eq!(plugin_data_id(".jasper/plugins/reading-time/main.js"), None);
    }
}

#[cfg(test)]
mod echo_tests {
    use super::*;

    #[test]
    fn suppressed_event_is_revived_only_when_content_changed() {
        let dir = tempfile::tempdir().unwrap();
        // Vault roots are canonical in production (macOS /var is a symlink).
        let root = dir.path().canonicalize().unwrap();
        let note = root.join("a.md");
        std::fs::write(&note, "ours").unwrap();
        let cache = RwLock::new(MetadataCache::build(&root).unwrap());
        let batch = vec![("modified", "a.md".to_string())];

        let mut emit = Vec::new();
        revive_external_edits(&root, &cache, &batch, &mut emit);
        assert!(emit.is_empty(), "a plain echo stays suppressed");

        std::fs::write(&note, "someone else's longer text").unwrap();
        revive_external_edits(&root, &cache, &batch, &mut emit);
        assert_eq!(emit, batch);
    }
}
