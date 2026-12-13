//! Looking at a remote before a vault is connected to it: what is there,
//! and what the native confirmation says about it. Nothing here writes to
//! the remote or stores anything.

use std::path::{Path, PathBuf};

use tauri::AppHandle;

use crate::sync::cloud::git::{GitRemote, GitStore};
use crate::sync::cloud::io::in_cloud_folder;
use crate::sync::cloud::remote::{self, LoadError, RemoteCache};
use crate::sync::cloud::runner::SyncDevice;
use crate::sync::cloud::state::{RemoteConfig, SyncSettings};
use crate::sync::cloud::store::ObjectStore;
use crate::sync::cloud::webdav::WebDavStore;

use super::{load_settings, SyncError, SyncPreview};

fn io_error(error: impl std::fmt::Display) -> SyncError {
    SyncError::Io(error.to_string())
}

/// A user name for a WebDAV remote: no line breaks, nothing hidden.
fn user_name(username: &str) -> Result<String, SyncError> {
    let name = username.trim();
    if name.len() > 256 || name.chars().any(|c| c.is_control() || c == ':') {
        return Err(SyncError::Invalid("invalid user name".into()));
    }
    Ok(name.to_owned())
}

/// Bring the remote, the user name and the password into shape. With no
/// password typed for the remote already configured, the stored one is
/// used.
pub(super) fn prepare(
    app: &AppHandle,
    id: &str,
    dir: &Path,
    mut remote: RemoteConfig,
    username: String,
    password: String,
) -> Result<(RemoteConfig, String, String), SyncError> {
    remote.normalize()?;
    let username = user_name(&username)?;
    let mut stored = None;
    if password.is_empty() && load_settings(dir)?.is_some_and(|settings| settings.remote == remote)
    {
        stored = super::super::read_password(app, id).map_err(SyncError::Keychain)?;
    }
    let password = match (password.is_empty(), stored) {
        (true, stored) => stored.unwrap_or_default(),
        (false, _) => password,
    };
    Ok((remote, username, password))
}

/// Names the remote a probe clone was last fetched from.
const PROBE_MARK: &str = "jasper-probe";

fn probe_mark(url: &str, branch: &str) -> String {
    format!("{url}\n{branch}")
}

/// The clone a remote is looked at through, emptied when it last looked at
/// another one. A remote with nothing pushed yet has no branch to fetch, and
/// the fetch then leaves the clone as it was: with the last remote's files in
/// it, which the preview and the confirmation would report as this one's.
fn probe_folder(dir: &Path, url: &str, branch: &str) -> PathBuf {
    let folder = dir.join("probe");
    let last = std::fs::read_to_string(folder.join(PROBE_MARK)).ok();
    if last.as_deref() != Some(probe_mark(url, branch).as_str()) {
        let _ = std::fs::remove_dir_all(&folder);
    }
    folder
}

/// A store that is only looked at: kept apart from the sync thread's own,
/// so looking at another remote never re-points the working clone.
fn look_at(
    dir: &Path,
    remote: &RemoteConfig,
    device_id: &str,
    username: &str,
    password: &str,
) -> Result<Box<dyn ObjectStore>, SyncError> {
    let store: Box<dyn ObjectStore> = match remote {
        RemoteConfig::Git { url, branch, .. } => {
            let folder = probe_folder(dir, url, branch);
            let store = GitStore::open(
                &folder,
                &GitRemote {
                    url: url.clone(),
                    branch: branch.clone(),
                },
                device_id,
            )
            .map_err(io_error)?;
            // Git leaves a file it does not know alone in its own folder.
            let _ = std::fs::write(folder.join(PROBE_MARK), probe_mark(url, branch));
            Box::new(store)
        }
        RemoteConfig::WebDav { url, .. } => {
            Box::new(WebDavStore::open(url, username, password).map_err(io_error)?)
        }
    };
    Ok(store)
}

/// Read the remote. Nothing is written and nothing is stored. `root` is the
/// vault's own folder, looked at for the cloud-folder warning.
pub(super) fn probe(
    dir: &Path,
    remote: &RemoteConfig,
    username: &str,
    password: &str,
    vault: &str,
    root: &Path,
) -> Result<SyncPreview, SyncError> {
    let device_id = match load_settings(dir)? {
        Some(settings) if settings.remote == *remote => settings.device_id,
        _ => SyncSettings::new(remote.clone())?.device_id,
    };
    let store = look_at(dir, remote, &device_id, username, password)?;
    store.refresh()?;
    let view = remote::load(store.as_ref(), &mut RemoteCache::default(), &device_id).map_err(
        |e| match e {
            LoadError::Store(error) => error.into(),
            LoadError::Corrupt(message) => SyncError::Invalid(format!(
                "the remote holds something Jasper cannot read: {message}"
            )),
        },
    )?;
    let devices: Vec<SyncDevice> = view
        .devices
        .iter()
        .filter(|(id, _)| id.as_str() != device_id)
        .map(|(id, index)| SyncDevice {
            id: id.clone(),
            name: index.device.clone(),
            label: index.label.clone(),
            app: index.app.clone(),
        })
        .collect();
    Ok(SyncPreview {
        other_vault: devices
            .iter()
            .any(|device| !device.label.is_empty() && device.label != vault),
        files: view.entries.values().filter(|entry| !entry.deleted).count(),
        devices,
        cloud_folder: in_cloud_folder(root),
    })
}

/// The one decision a page script must not be able to make on its own.
pub(super) fn connect_message(remote: &RemoteConfig, preview: &SyncPreview, vault: &str) -> String {
    let where_to = match remote {
        RemoteConfig::Git { url, branch, .. } => {
            format!(
                "{} (branch {})",
                jasper_core::security::single_line_display(url),
                jasper_core::security::single_line_display(branch)
            )
        }
        RemoteConfig::WebDav { url, .. } => jasper_core::security::single_line_display(url),
    };
    let vault = jasper_core::security::single_line_display(vault);
    let others = match preview.devices.len() {
        0 => "No other device syncs there yet.".to_owned(),
        1 => "One other device syncs there.".to_owned(),
        more => format!("{more} devices sync there."),
    };
    let other_vault = if preview.other_vault {
        " They sync a vault with another name than this one's."
    } else {
        ""
    };
    let cloud_folder = if preview.cloud_folder {
        " This vault is in a folder another program syncs (Dropbox, iCloud Drive, \
         OneDrive). Syncing it here as well makes the two race over the same files."
    } else {
        ""
    };
    format!(
        "Jasper will keep the files of \"{vault}\" in sync with:\n{where_to}\n\n\
             Everything that syncs is stored there, readable by anyone who can open \
             that storage. Continue only if you set this up yourself.\n\n{others}{other_vault}{cloud_folder}"
    )
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
