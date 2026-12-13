//! Reading and writing the two files sync keeps per vault, under
//! `<app_config_dir>/sync/<vault_id>/`. See [`super::state`].

use std::io::Read;
use std::path::{Path, PathBuf};

use super::memory::SyncState;
use super::{StateError, SyncSettings, CONFIG_FILE, MAX_CONFIG_BYTES, MAX_STATE_BYTES, STATE_FILE};

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join(CONFIG_FILE)
}

pub fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}

fn read_capped(path: &Path, max: u64, what: &'static str) -> Result<Option<String>, StateError> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StateError::Read(what, e.to_string())),
    };
    let mut text = String::new();
    file.by_ref()
        .take(max + 1)
        .read_to_string(&mut text)
        .map_err(|e| StateError::Corrupt(what, e.to_string()))?;
    if text.len() as u64 > max {
        return Err(StateError::Corrupt(what, "larger than allowed".into()));
    }
    Ok(Some(text))
}

/// `None` when sync was never set up for this vault.
pub fn load_config(dir: &Path) -> Result<Option<SyncSettings>, StateError> {
    let Some(text) = read_capped(&config_path(dir), MAX_CONFIG_BYTES, "config")? else {
        return Ok(None);
    };
    let mut settings: SyncSettings =
        serde_json::from_str(&text).map_err(|e| StateError::Corrupt("config", e.to_string()))?;
    settings.normalize()?;
    Ok(Some(settings))
}

pub fn save_config(dir: &Path, settings: &SyncSettings) -> Result<(), StateError> {
    let json = serde_json::to_string_pretty(settings).expect("SyncSettings always serializes");
    crate::config::atomic_write_json(&config_path(dir), &json)
        .map_err(|e| StateError::Write("config", e.to_string()))
}

pub fn load_state(dir: &Path) -> Result<SyncState, StateError> {
    let Some(text) = read_capped(&state_path(dir), MAX_STATE_BYTES, "state")? else {
        return Ok(SyncState::default());
    };
    let mut state: SyncState =
        serde_json::from_str(&text).map_err(|e| StateError::Corrupt("state", e.to_string()))?;
    state.sanitize();
    Ok(state)
}

pub fn save_state(dir: &Path, state: &SyncState) -> Result<(), StateError> {
    let json = serde_json::to_string(state).expect("SyncState always serializes");
    crate::config::atomic_write_json(&state_path(dir), &json)
        .map_err(|e| StateError::Write("state", e.to_string()))
}
