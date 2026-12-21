//! Global config + vault registry.
//!
//! ## Persistence model (EH-0009 + EH-0015)
//!
//! Global application state lives in a single typed JSON file at
//! `<app_config_dir>/jasper.json`:
//!   - `vaults`: the registry, a `BTreeMap<vaultId, VaultEntry>` where each
//!     entry is `{ path, ts (epoch ms), open }`. A `vaultId` is 16 lowercase
//!     hex chars (mirrors Obsidian's `ct(16)`).
//!   - a `vault_path` convenience pointer (the registry is the source of truth).
//!   - global flags from the EH-0015 schema (`insider`, `update_disabled`,
//!     `disable_gpu`, `frame`, `cli`). `update_disabled` skips automatic update
//!     checks on startup; `disable_gpu` applies software-rendering env flags on
//!     Linux/Windows before webview creation; `frame` is retained for schema
//!     compatibility (unused in UI). Ad-block/icon are intentionally
//!     omitted: those subsystems don't exist yet.
//!
//! **Appearance** (`accent_color`, `font_size`, `delete_mode`) is **per-vault**,
//! stored under `<vault>/.jasper/{appearance,app}.json` — see
//! [`crate::vault_config`]. The no-vault (starter) state uses hardcoded Rust
//! defaults in that module. (Previously these lived globally here; the move to
//! per-vault is card EH-0015 §2.)
//!
//! Per-vault window-state bounds live in their own file
//! `<app_config_dir>/<vaultId>.json`, saved on unload and restored on load.
//!
//! ## Atomicity
//! Obsidian's config writes are *non-atomic* (direct truncate-and-overwrite;
//! see the EH-0015 card). We keep our existing temp-then-rename atomic write
//! for every persisted file here — strictly better, no regression risk.
//!
//! ## Migration
//! On the first load after this change, if `jasper.json` is absent but the
//! legacy `settings.json` exists, its `vault_path` is read once into a fresh
//! `jasper.json` and the old file is left in place (not deleted, so a downgrade
//! can still read it). Legacy global appearance values are lifted into the
//! first-opened vault's `.jasper/appearance.json` by [`crate::vault_config`].

/// Keeps a config file that did not load when defaults replace it.
mod aside;
/// Global date/time display preferences (format, first weekday, 24h clock).
pub mod datetime;
/// Pre-init software rendering flags from `jasper.json` (`disable_gpu`).
pub mod gpu;
/// Disk I/O helpers for loading and saving configuration files.
pub mod io;
/// Vault registry management (adding, removing, and resolving vaults).
pub mod registry;
/// Typed configurations and setting structures.
pub mod types;
/// Window state persistence handlers.
pub mod window;

#[cfg(test)]
mod tests;

// Re-exports
pub use gpu::apply_disable_gpu_from_config;
pub use io::{
    load_global, load_settings, save_global, save_settings, MAX_VAULT_JSON_SIZE, VAULT_CONFIG_DIR,
};
pub use registry::{
    new_vault_id, prune_missing, prune_temporary, reconcile_legacy_vault_path, remove_vault_id,
    resolve_vault, should_show_starter, upsert_temporary_vault, upsert_vault_by_path,
    vaults_due_for_reopen,
};
pub use types::{FrameStyle, GlobalConfig, Settings, SettingsError, VaultEntry, WindowState};
pub use window::{delete_window_state, load_window_state, save_window_state};

pub(crate) use aside::note_load;
#[cfg(test)]
pub(crate) use io::persist_to;
pub(crate) use io::{atomic_write_json, persist, read_capped_json};
#[cfg(test)]
pub(crate) use window::window_state_path;
