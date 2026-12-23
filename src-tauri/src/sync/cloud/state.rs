//! Per-device sync configuration and state.
//!
//! Both live outside the vault, in `<app_config_dir>/sync/<vault_id>/`, for
//! the same reason File Recovery does: they are this device's business and
//! must never travel with the vault. A vault folder is synced input anyone
//! can write to, so a sync target read from it would let a hostile vault
//! choose where the next device uploads. Secrets (a WebDAV password) are not
//! here at all: they go to the OS keychain.
//!
//! The settings are here; what a remote address must satisfy is in
//! [`state_address`], the engine's memory of the remote and its log in
//! [`state_memory`], and the two files in [`state_files`].

use serde::{Deserialize, Serialize};

use super::keys::{is_device_id, SyncFilter};
use super::merge::ConflictPolicy;
use super::object::MAX_DEVICE_NAME;

pub const CONFIG_FILE: &str = "config.json";
pub const STATE_FILE: &str = "state.json";
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_STATE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_URL_LEN: usize = 2048;
/// Sync log entries kept; the oldest are dropped first.
pub const MAX_LOG_ENTRIES: usize = 500;
const MAX_LOG_TEXT: usize = 300;
/// How long a user's "resume anyway" holds.
pub const APPROVAL_MS: u64 = 10 * 60 * 1000;
pub const PAUSE_USER: &str = "user";
pub const PAUSE_EMPTY_VAULT: &str = "empty-vault";
pub const PAUSE_MASS_DELETION: &str = "mass-deletion";
pub const PAUSE_ERROR: &str = "error";
const PAUSE_REASONS: &[&str] = &[
    PAUSE_USER,
    PAUSE_EMPTY_VAULT,
    PAUSE_MASS_DELETION,
    PAUSE_ERROR,
];
/// The guards a user may approve for ten minutes to get past a pause.
pub const GUARDS: &[&str] = &[PAUSE_EMPTY_VAULT, PAUSE_MASS_DELETION];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    #[error("{0}")]
    Invalid(String),
    #[error("could not read sync {0}: {1}")]
    Read(&'static str, String),
    #[error("sync {0} is unreadable (corrupt or truncated): {1}")]
    Corrupt(&'static str, String),
    #[error("could not write sync {0}: {1}")]
    Write(&'static str, String),
}

// ── configuration ───────────────────────────────────────────────────────

/// Which remote a vault syncs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RemoteConfig {
    /// A private git repository, reached through the user's own `git`.
    Git {
        url: String,
        #[serde(default = "default_branch")]
        branch: String,
        /// Also keep a readable copy of each file at its real path, so the
        /// notes can be browsed on GitHub/GitLab.
        #[serde(default = "default_true")]
        mirror: bool,
    },
    /// A WebDAV share: Nextcloud, ownCloud, SFTPGo, Apache `mod_dav`, ...
    WebDav {
        url: String,
        #[serde(default)]
        username: String,
    },
}

fn default_branch() -> String {
    "main".into()
}

fn default_true() -> bool {
    true
}

fn default_device_name() -> String {
    "Jasper".into()
}

fn default_max_file_mb() -> u64 {
    100
}

fn default_history_days() -> u64 {
    90
}

fn default_poll() -> u64 {
    30
}

const GIT_ADDRESS_HELP: &str =
    "git remotes must use https://, ssh://, git@host:path or an absolute local path";
const WEBDAV_ADDRESS_HELP: &str =
    "WebDAV remotes must use https:// (http:// is allowed on localhost only)";

impl RemoteConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            RemoteConfig::Git { .. } => "git",
            RemoteConfig::WebDav { .. } => "webdav",
        }
    }

    pub fn url(&self) -> &str {
        match self {
            RemoteConfig::Git { url, .. } | RemoteConfig::WebDav { url, .. } => url,
        }
    }

    fn set_url(&mut self, url: String) {
        match self {
            RemoteConfig::Git { url: slot, .. } | RemoteConfig::WebDav { url: slot, .. } => {
                *slot = url
            }
        }
    }

    /// Short human-readable name of the remote: the repository or folder.
    pub fn label(&self) -> String {
        let trimmed = self.url().trim_end_matches('/');
        let name = trimmed.rsplit(['/', ':']).next().unwrap_or(trimmed);
        let name = name.strip_suffix(".git").unwrap_or(name);
        if name.is_empty() {
            self.url().to_owned()
        } else {
            name.to_owned()
        }
    }

    /// True when the remote would send the vault over a cleartext connection.
    /// Loopback HTTP is the one exception: a sync target on this machine.
    pub fn is_plain_http(&self) -> bool {
        match self {
            RemoteConfig::Git { .. } => false,
            RemoteConfig::WebDav { url, .. } => tauri::Url::parse(url)
                .map(|parsed| parsed.scheme() == "http" && !is_loopback(&parsed))
                .unwrap_or(false),
        }
    }

    /// Trim and structurally validate a user-entered remote. Structural
    /// only: whether it exists and is reachable is checked when connecting.
    pub fn normalize(&mut self) -> Result<(), StateError> {
        let url = self.url().trim().trim_end_matches('/').to_owned();
        check_basics(&url)?;
        match self {
            RemoteConfig::Git { branch, .. } => {
                validate_git_address(&url)?;
                let name = branch.trim().trim_start_matches("refs/heads/").to_owned();
                if !is_valid_branch_name(&name) {
                    return Err(StateError::Invalid("invalid branch name".into()));
                }
                self.set_url(url);
                if let RemoteConfig::Git { branch, .. } = self {
                    *branch = name;
                }
            }
            RemoteConfig::WebDav { username, .. } => {
                let parsed = parse_url(&url, WEBDAV_ADDRESS_HELP, false)?;
                if parsed.query().is_some() || parsed.fragment().is_some() {
                    return Err(StateError::Invalid(
                        "the WebDAV address must not contain a query or fragment".into(),
                    ));
                }
                // The user name has its own field here, so one in the address
                // would only be saved twice.
                if parsed.password().is_some() || !parsed.username().is_empty() {
                    return Err(StateError::Invalid(
                        "remove the user name or password from the address; the password is kept in the keychain".into(),
                    ));
                }
                let name = username.trim().to_owned();
                if name.len() > 256 || name.chars().any(|c| c.is_control() || c == ':') {
                    return Err(StateError::Invalid("invalid user name".into()));
                }
                self.set_url(url);
                if let RemoteConfig::WebDav { username, .. } = self {
                    *username = name;
                }
            }
        }
        Ok(())
    }
}
// ── settings ────────────────────────────────────────────────────────────

/// Everything this device needs to sync one vault. No secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSettings {
    pub remote: RemoteConfig,
    pub device_id: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default)]
    pub conflict: ConflictPolicy,
    #[serde(default)]
    pub filter: SyncFilter,
    /// Files above this size are skipped. Capped by the vault's binary read
    /// limit, which is 100 MB.
    #[serde(default = "default_max_file_mb")]
    pub max_file_mb: u64,
    /// Days to keep old versions on the remote. `0` keeps them forever.
    #[serde(default = "default_history_days")]
    pub history_days: u64,
    /// How often to look for changes made on other devices.
    #[serde(default = "default_poll")]
    pub poll_secs: u64,
    #[serde(default)]
    pub paused: bool,
    /// Why sync is paused, as a key the UI translates (`sync.pause.<code>`):
    /// `user`, `empty-vault`, `mass-deletion` or `error`.
    #[serde(default)]
    pub pause_reason: Option<String>,
}

impl SyncSettings {
    pub fn new(remote: RemoteConfig) -> Result<Self, StateError> {
        let mut settings = Self {
            remote,
            device_id: super::keys::new_device_id()
                .map_err(|e| StateError::Invalid(e.to_string()))?,
            device_name: default_device_name(),
            conflict: ConflictPolicy::default(),
            filter: SyncFilter::default(),
            max_file_mb: default_max_file_mb(),
            history_days: default_history_days(),
            poll_secs: default_poll(),
            paused: false,
            pause_reason: None,
        };
        settings.normalize()?;
        Ok(settings)
    }

    /// Clamp every field to its sane range. The frontend is not trusted to
    /// validate, and neither is a hand-edited or migrated config file.
    pub fn normalize(&mut self) -> Result<(), StateError> {
        self.remote.normalize()?;
        if !is_device_id(&self.device_id) {
            return Err(StateError::Invalid("invalid device id".into()));
        }
        let name = self.device_name.trim();
        let name = if name.is_empty() || name.encode_utf16().count() > MAX_DEVICE_NAME {
            default_device_name()
        } else {
            name.to_owned()
        };
        self.device_name = name;
        self.max_file_mb = self
            .max_file_mb
            .clamp(1, crate::fsio::MAX_BINARY_FILE_SIZE / (1024 * 1024));
        self.history_days = if self.history_days == 0 {
            0
        } else {
            self.history_days.clamp(1, 3650)
        };
        self.poll_secs = self.poll_secs.clamp(5, 600);
        self.filter.excluded_folders =
            SyncFilter::normalize_folders(std::mem::take(&mut self.filter.excluded_folders));
        // Only the engine's own codes; anything else would show as a raw key.
        if self
            .pause_reason
            .as_deref()
            .is_some_and(|r| !PAUSE_REASONS.contains(&r))
        {
            self.pause_reason = Some("error".into());
        }
        if !self.paused {
            self.pause_reason = None;
        }
        Ok(())
    }

    pub fn max_file_bytes(&self) -> u64 {
        self.max_file_mb * 1024 * 1024
    }
}

// ── the rest of the module ───────────────────────────────────────────

#[path = "state_address.rs"]
mod address;
#[path = "state_files.rs"]
mod files;
#[path = "state_memory.rs"]
mod memory;

use address::{check_basics, is_loopback, parse_url};
pub(crate) use address::{is_valid_branch_name, validate_git_address};
pub use files::{config_path, load_config, load_state, save_config, save_state, state_path};
pub use memory::{log_detail, Approval, BaseEntry, LogEntry, Origin, SyncState};

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
