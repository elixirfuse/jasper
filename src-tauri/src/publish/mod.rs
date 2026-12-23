//! Jasper Publish: local-first static site generator, diff/filter engine,
//! and built-in loopback preview server.

pub mod cli;
pub mod config;
pub mod diff;
pub mod generator;
pub mod manifest;
pub mod preview;
pub mod site_assets;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::VaultError;
pub use config::{
    load_publish_config, normalize_folder_filter, publish_config_path, save_publish_config,
    update_publish_config, validate_base_url, validate_output_dir, validate_slug, PublishConfig,
    PublishSite, SiteOptions,
};
pub use diff::{
    compare_published_file, evaluate_publish_flag, find_linked_files, is_supported_publish_file,
    scan_changes, sha256_hex, CompareResult, DiffLine, PublishDiffItem, PublishScanResult,
    MAX_PUBLISH_FILE_SIZE, SPECIAL_PUBLISH_FILES,
};
pub use generator::{apply_publish_changes, rebuild_site, ChangeAction, PublishProgressEvent};
pub use manifest::{load_manifest, save_manifest, PublishManifest, PublishedEntry};
pub use preview::{start_preview, PreviewHandle, PreviewStatus};

/// Per-app-session slots for Jasper Publish (pending picker dir, active cancel
/// token, and loopback preview server). Cleared on vault close / switch.
#[derive(Default)]
pub struct PublishSlots {
    pub pending_output_dir: Mutex<Option<PathBuf>>,
    pub running_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub preview: Mutex<Option<PreviewHandle>>,
    /// Held for each load-edit-save of `publish.json`
    /// (`config::update_publish_config`).
    pub config_lock: Mutex<()>,
    /// Held for each load, rebuild and save of an output folder ([`Self::build`]).
    pub build_lock: Mutex<()>,
}

/// The "a publish is running" slot, freed on every way out of the run.
pub struct PublishRun<'a> {
    slots: &'a PublishSlots,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for PublishRun<'_> {
    fn drop(&mut self) {
        self.slots.end_run(&self.cancel);
    }
}

impl PublishSlots {
    /// [`Self::begin_run`] with the matching `end_run` on drop.
    pub fn start_run(&self) -> Option<PublishRun<'_>> {
        let cancel = self.begin_run()?;
        Some(PublishRun {
            slots: self,
            cancel,
        })
    }

    /// Run `f`, which loads and saves the output folder's manifest, with no
    /// other build in between: the later save dropped the pages the other one
    /// had just published, and those could never be unpublished. Waits for a
    /// running build, so never call it with the config or cache lock held. `f`
    /// gets the site as saved NOW, so a build that waited uses the new options.
    pub fn build<T>(
        &self,
        vault_root: &Path,
        site_id: &str,
        f: impl FnOnce(&PublishSite) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        let _guard = self.build_lock.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = load_publish_config(vault_root);
        let site = cfg.sites.iter().find(|s| s.id == site_id);
        f(site.ok_or(VaultError::NotFound)?)
    }

    /// Take the "a publish is running" slot, or `None` while another holds it.
    /// Every exit of the run must reach `end_run`, or publishing stays blocked
    /// until the vault is reopened.
    pub fn begin_run(&self) -> Option<Arc<AtomicBool>> {
        let mut slot = self
            .running_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return None;
        }
        Some(Arc::clone(slot.insert(Arc::new(AtomicBool::new(false)))))
    }

    /// Free the slot if `run` still holds it: `reset` may have emptied it and
    /// a publish of the next vault taken it.
    pub fn end_run(&self, run: &Arc<AtomicBool>) {
        let mut slot = self
            .running_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|held| Arc::ptr_eq(held, run)) {
            *slot = None;
        }
    }

    /// Cancel any in-flight publish, drop any pending folder pick, and stop
    /// any running preview server.
    pub fn reset(&self) {
        *self
            .pending_output_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(flag) = self
            .running_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self
            .preview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.stop();
        }
    }
}
