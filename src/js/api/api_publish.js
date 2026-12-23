/* ═══════════════════════════════════════════════════════
   JASPER UI — api_publish.js
   Tauri command & event wrappers for Jasper Publish.
   Loaded right after api_settings.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Every command that edits `.jasper/publish.json` goes through one chain, so
// two edits sent in a row are applied in the order they were sent.
function _publishWrite(run) {
  return _serialWrite('.jasper/publish.json', run);
}

Object.assign(api, {
  publishGetConfig() {
    return window.__TAURI__.core.invoke('publish_get_config')
      .catch(err => { throw _normaliseError(err); });
  },

  publishPickOutputDir(siteId) {
    return window.__TAURI__.core.invoke('publish_pick_output_dir', {
      siteId: siteId || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishCreateSite(name, slug, baseUrl) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_create_site', {
      name,
      slug,
      baseUrl: baseUrl || '',
    })).catch(err => { throw _normaliseError(err); });
  },

  publishUpdateSite(siteId, name, slug, baseUrl) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_update_site', {
      siteId,
      name,
      slug,
      baseUrl: baseUrl || '',
    })).catch(err => { throw _normaliseError(err); });
  },

  publishDeleteSite(siteId) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_delete_site', { siteId }))
      .catch(err => { throw _normaliseError(err); });
  },

  publishSetActiveSite(siteId) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_set_active_site', { siteId }))
      .catch(err => { throw _normaliseError(err); });
  },

  publishSetFilters(siteId, included, excluded) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_set_filters', {
      siteId,
      included,
      excluded,
    })).catch(err => { throw _normaliseError(err); });
  },

  publishSaveOptions(siteId, options) {
    return _publishWrite(() => window.__TAURI__.core.invoke('publish_save_options', {
      siteId,
      options,
    })).catch(err => { throw _normaliseError(err); });
  },

  publishScanChanges(siteId) {
    return window.__TAURI__.core.invoke('publish_scan_changes', {
      siteId: siteId || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishFindLinked(siteId, selectedPaths) {
    return window.__TAURI__.core.invoke('publish_find_linked', {
      siteId: siteId || null,
      selectedPaths,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishApplyChanges(siteId, actions) {
    return window.__TAURI__.core.invoke('publish_apply_changes', {
      siteId: siteId || null,
      actions,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishCancel() {
    return window.__TAURI__.core.invoke('publish_cancel')
      .catch(err => { throw _normaliseError(err); });
  },

  publishCompareFile(siteId, path) {
    return window.__TAURI__.core.invoke('publish_compare_file', {
      siteId: siteId || null,
      path,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishRestoreFile(siteId, path) {
    return window.__TAURI__.core.invoke('publish_restore_file', {
      siteId: siteId || null,
      path,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishStartPreview(siteId) {
    return window.__TAURI__.core.invoke('publish_start_preview', {
      siteId: siteId || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishStopPreview() {
    return window.__TAURI__.core.invoke('publish_stop_preview')
      .catch(err => { throw _normaliseError(err); });
  },

  publishPreviewStatus() {
    return window.__TAURI__.core.invoke('publish_preview_status')
      .catch(err => { throw _normaliseError(err); });
  },

  publishOpenPreview(siteId, path) {
    return window.__TAURI__.core.invoke('publish_open_preview', {
      siteId: siteId || null,
      path: path || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  publishOpenOutputFolder(siteId) {
    return window.__TAURI__.core.invoke('publish_open_output_folder', {
      siteId: siteId || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  listenPublishProgress(cb) {
    const ev = window.__TAURI__ && window.__TAURI__.event;
    if (!ev || typeof ev.listen !== 'function') return Promise.resolve(() => {});
    // This window only: another window can be publishing its own vault.
    return listenThisWindow('publish://progress', event => {
      if (typeof cb === 'function') cb(event && event.payload);
    });
  },
});
