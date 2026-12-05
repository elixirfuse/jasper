//! "Open file from outside the vault" + OS file associations (Obsidian 1.14
//! parity). Pure core: path validation, routing a file to a registered vault or
//! a TEMPORARY vault rooted at its parent folder, and the window-targeted
//! delivery queue. Tauri glue lives in `commands/external_open.rs`.
//!
//! Design: no read/write path bypasses `resolve_in_vault`. A file outside every
//! registered vault is opened by registering its parent folder as a temporary
//! vault and going through the normal `open_vault` path, so containment, the
//! session token and the watcher all apply unchanged. The output is the same
//! `cli://open-vault` / `cli://open-file` event pair the CLI already emits, so
//! the frontend reuses its vault-switch-gated dispatcher.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::config::{upsert_temporary_vault, GlobalConfig};

/// Extensions Jasper accepts from the OS / file picker (lowercase, no dot).
/// Mirrored by `bundle.fileAssociations` in tauri.conf.json and by
/// `EXTERNAL_OPEN_EXTENSIONS` in src/js/core/external_open.js.
pub const OPENABLE_EXTENSIONS: &[&str] = &["md", "markdown", "base", "canvas"];

/// A queued/emitted frontend event: `(name, json_payload)`.
pub type OpenEvent = (&'static str, String);

/// True when `p` has one of [`OPENABLE_EXTENSIONS`] (case-insensitive).
pub fn has_openable_extension(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| OPENABLE_EXTENSIONS.contains(&e.as_str()))
}

/// Turn one argv token / opened URL into a candidate path. Accepts a plain path
/// or a `file://` URL (macOS `RunEvent::Opened`, some Linux launchers). Rejects
/// `-`-prefixed flags and every other URL scheme. A relative path is joined to
/// `cwd` (the launching process's working dir) when one is given.
pub fn arg_to_path(arg: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let arg = arg.trim();
    if arg.is_empty() || arg.starts_with('-') {
        return None;
    }
    if arg.len() >= 7 && arg[..7].eq_ignore_ascii_case("file://") {
        return tauri::Url::parse(arg).ok()?.to_file_path().ok();
    }
    // Any other scheme (`https://`, `jasper://`, ...) is not a file. A Windows
    // drive path (`C:\x.md`) has no `://`, so it is unaffected.
    if arg.contains("://") {
        return None;
    }
    let p = PathBuf::from(arg);
    if p.is_absolute() {
        Some(p)
    } else {
        cwd.map(|c| c.join(p))
    }
}

/// Validate a candidate: it must exist, canonicalize, be a regular file, and
/// carry an openable extension. The extension is checked on the CANONICAL path
/// so a `notes.md` symlink pointing at a non-note file is rejected. Returns the
/// canonical path.
pub fn validate_openable_file(p: &Path) -> Option<PathBuf> {
    let canon = p.canonicalize().ok()?;
    let meta = std::fs::metadata(&canon).ok()?;
    if !meta.is_file() || !has_openable_extension(&canon) {
        return None;
    }
    Some(canon)
}

/// Collect every valid openable file from an argv list (argv[0], the binary,
/// is skipped). Invalid / non-file tokens are ignored, never errors.
pub fn openable_files_from_args(argv: &[String], cwd: Option<&Path>) -> Vec<PathBuf> {
    argv.iter()
        .skip(1)
        .filter_map(|a| arg_to_path(a, cwd))
        .filter_map(|p| validate_openable_file(&p))
        .collect()
}

/// Where an external file should open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalOpenPlan {
    /// The file lives inside an existing registry entry (registered or an
    /// already-created temporary vault): open that vault + file directly.
    Registered { vault_id: String, rel_path: String },
    /// Open `parent` as a new temporary vault, then `rel_path` (the file name).
    Temporary { parent: PathBuf, rel_path: String },
}

/// Why a file outside every vault cannot get a temporary vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// Path has no usable parent or a non-UTF-8 component.
    InvalidPath,
    /// Parent is a filesystem root, the home directory, or inside the app
    /// install dir: indexing/watching it is unbounded or unsafe.
    TooBroad(String),
    /// Parent contains a registered vault (#43 nesting rule: overlapping
    /// watcher scopes and another vault's `.jasper/` indexed as content).
    ContainsVault(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::InvalidPath => write!(f, "invalid file path"),
            PlanError::TooBroad(p) => {
                write!(
                    f,
                    "refusing to open {p} as a temporary vault (folder too broad)"
                )
            }
            PlanError::ContainsVault(p) => {
                write!(
                    f,
                    "folder contains the registered vault {p}; open that vault instead"
                )
            }
        }
    }
}

/// Folders that must never become a temporary vault root.
#[derive(Debug, Clone, Default)]
pub struct Guards {
    pub home: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
}

impl Guards {
    /// Guards for the running process (home dir from the environment, install
    /// dir from the current executable).
    pub fn current() -> Self {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .and_then(|h| h.canonicalize().ok());
        let install_dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf))
            .and_then(|d| d.canonicalize().ok());
        Guards { home, install_dir }
    }
}

/// `/`-joined vault-relative path, or `None` for a non-UTF-8 / non-normal
/// component (a canonical path has neither `.` nor `..`).
fn rel_string(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Decide where canonical `file` opens. Pure over `cfg` + the filesystem
/// (registry paths are canonicalized; unreachable ones are skipped).
pub fn plan_external_open(
    cfg: &GlobalConfig,
    file: &Path,
    guards: &Guards,
) -> Result<ExternalOpenPlan, PlanError> {
    // Deepest containing registry entry wins (temporary entries included, so a
    // second file from the same folder reuses the open temporary vault).
    let mut best: Option<(String, PathBuf)> = None;
    for (id, entry) in &cfg.vaults {
        let Ok(root) = Path::new(&entry.path).canonicalize() else {
            continue;
        };
        if file != root
            && file.starts_with(&root)
            && best
                .as_ref()
                .is_none_or(|(_, b)| root.components().count() > b.components().count())
        {
            best = Some((id.clone(), root));
        }
    }
    if let Some((vault_id, root)) = best {
        let rel = file
            .strip_prefix(&root)
            .map_err(|_| PlanError::InvalidPath)?;
        let rel_path = rel_string(rel).ok_or(PlanError::InvalidPath)?;
        return Ok(ExternalOpenPlan::Registered { vault_id, rel_path });
    }

    let parent = file.parent().ok_or(PlanError::InvalidPath)?;
    let rel_path = file
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .ok_or(PlanError::InvalidPath)?;
    let shown = parent.display().to_string();
    let is_fs_root = parent.parent().is_none();
    let is_home = guards.home.as_deref() == Some(parent);
    let in_install = guards
        .install_dir
        .as_deref()
        .is_some_and(|d| parent.starts_with(d));
    if is_fs_root || is_home || in_install {
        return Err(PlanError::TooBroad(shown));
    }
    for entry in cfg.vaults.values().filter(|e| !e.temporary) {
        if let Ok(root) = Path::new(&entry.path).canonicalize() {
            if root.starts_with(parent) {
                return Err(PlanError::ContainsVault(entry.path.clone()));
            }
        }
    }
    Ok(ExternalOpenPlan::Temporary {
        parent: parent.to_path_buf(),
        rel_path,
    })
}

/// The frontend event sequence for opening `rel_path` in `vault_id`: an
/// `open-vault` first only when that vault isn't already the active one.
pub fn open_events(active_id: Option<&str>, vault_id: &str, rel_path: &str) -> Vec<OpenEvent> {
    let mut out = Vec::with_capacity(2);
    if active_id != Some(vault_id) {
        out.push(("cli://open-vault", serde_json::json!(vault_id).to_string()));
    }
    out.push((
        "cli://open-file",
        serde_json::json!({ "vault_id": vault_id, "rel_path": rel_path }).to_string(),
    ));
    out
}

/// Result of routing a batch of files.
#[derive(Debug, Default, PartialEq)]
pub struct RouteOutcome {
    pub events: Vec<OpenEvent>,
    /// Human-readable per-file failures (surfaced as a toast).
    pub errors: Vec<String>,
    /// True when a temporary entry was added (caller persists the registry).
    pub registry_changed: bool,
}

/// Route already-validated canonical files, in order. Registers a temporary
/// vault for each parent outside every vault. `active_id` advances as each
/// file's vault becomes the (queued) active one, so a second file in the same
/// folder doesn't emit a redundant `open-vault`.
pub fn route_files(
    cfg: &mut GlobalConfig,
    files: &[PathBuf],
    active_id: Option<&str>,
    guards: &Guards,
    gen_id: impl Fn() -> String,
) -> RouteOutcome {
    let mut out = RouteOutcome::default();
    let mut active = active_id.map(str::to_owned);
    for file in files {
        let (vault_id, rel_path) = match plan_external_open(cfg, file, guards) {
            Ok(ExternalOpenPlan::Registered { vault_id, rel_path }) => (vault_id, rel_path),
            Ok(ExternalOpenPlan::Temporary { parent, rel_path }) => {
                let id = upsert_temporary_vault(cfg, &parent.to_string_lossy(), &gen_id);
                out.registry_changed = true;
                (id, rel_path)
            }
            Err(e) => {
                out.errors.push(format!("{}: {e}", file.display()));
                continue;
            }
        };
        out.events
            .extend(open_events(active.as_deref(), &vault_id, &rel_path));
        active = Some(vault_id);
    }
    out
}

/// Window-targeted delivery for OS-originated opens. A window becomes "ready"
/// once its frontend drains the queue on boot (via `take_pending_cli_events`);
/// before that, events are held so a cold-start open isn't lost to a webview
/// that hasn't registered its listeners yet.
#[derive(Debug, Default)]
pub struct ExternalOpenQueue {
    ready: HashSet<String>,
    pending: Vec<OpenEvent>,
}

impl ExternalOpenQueue {
    /// Returns `Some(events)` when `target` is ready (caller emits them now);
    /// otherwise queues them and returns `None`.
    pub fn deliver_or_queue(
        &mut self,
        target: &str,
        events: Vec<OpenEvent>,
    ) -> Option<Vec<OpenEvent>> {
        if self.ready.contains(target) {
            Some(events)
        } else {
            self.pending.extend(events);
            None
        }
    }

    /// Drain for the window `label`: only the current `target` window gets the
    /// queued events (and is marked ready); any other window gets nothing.
    pub fn drain_for(&mut self, label: &str, target: &str) -> Vec<OpenEvent> {
        if label != target {
            return Vec::new();
        }
        self.ready.insert(label.to_owned());
        std::mem::take(&mut self.pending)
    }

    /// A destroyed window is no longer a live delivery target.
    pub fn forget(&mut self, label: &str) {
        self.ready.remove(label);
    }
}

#[cfg(test)]
mod tests {
    use crate::{AppState, VaultEntry, VaultIdentity};

    fn publish(state: &AppState, id: &str, temporary: bool) {
        state.config.lock().unwrap().vaults.insert(
            id.to_owned(),
            VaultEntry {
                path: format!("/v/{id}"),
                ts: 0,
                open: true,
                temporary,
            },
        );
        state.publish_identity(VaultIdentity {
            root: format!("/v/{id}").into(),
            token: "t".into(),
            id: id.to_owned(),
            case_insensitive: false,
        });
    }

    // The four flush_* helpers skip `.jasper/` writes exactly when this is true.
    #[test]
    fn active_vault_is_temporary_tracks_the_registry_flag() {
        let state = AppState::default();
        assert!(!state.active_vault_is_temporary(), "no vault open");
        publish(&state, "real", false);
        assert!(!state.active_vault_is_temporary());
        publish(&state, "temp", true);
        assert!(state.active_vault_is_temporary());
        state.clear_identity();
        assert!(!state.active_vault_is_temporary());
    }
}
