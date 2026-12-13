/* ═══════════════════════════════════════════════════════
   JASPER UI — api_sync.js
   Tauri command & event wrappers for sync and version history
   (commands/sync.rs). Loaded right after api_webviewer.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Every command here but sync_capabilities exists only in a build with the
// `sync` feature; there, calling one fails with "command not found". The UI
// asks once whether the build has sync (syncCapabilities) and hides itself
// when it does not.

function _syncInvoke(cmd, args) {
  return window.__TAURI__.core.invoke(cmd, args)
    .catch(err => { throw _normaliseError(err); });
}

Object.assign(api, {
  // Whether this build has sync. Never changes, so it is asked for once.
  syncCapabilities() {
    if (!api._syncCaps) {
      api._syncCaps = window.__TAURI__.core.invoke('sync_capabilities')
        .catch(() => ({ available: false }));
    }
    return api._syncCaps;
  },

  // SyncStatus: { phase, pause_reason, last_sync_ms, last_error, device_name,
  // devices, log, deleted }. `phase` is off|syncing|paused|error|idle.
  syncStatus() {
    return _syncInvoke('sync_status');
  },

  // SyncConfig, or null when this vault syncs with nothing. No secrets: only
  // `has_password` says whether one is stored.
  syncConfig() {
    return _syncInvoke('sync_config');
  },

  // `remote` is { kind: 'git', url, branch, mirror } or
  // { kind: 'web-dav', url, username }. The password is sent once and goes
  // to the OS credential store; it is never read back.
  syncPreview(remote, username, password) {
    return _syncInvoke('sync_preview', { remote, username, password });
  },

  // A native dialog confirms the connection before anything is written.
  syncConnect(remote, username, password) {
    return _syncInvoke('sync_connect', { remote, username, password });
  },

  syncDisconnect() {
    return _syncInvoke('sync_disconnect');
  },

  // Everything but the remote: device name, conflict handling, filters.
  syncSetConfig(config) {
    return _syncInvoke('sync_set_config', { config });
  },

  syncResetState() {
    return _syncInvoke('sync_reset_state');
  },

  syncPause(paused) {
    return _syncInvoke('sync_pause', { paused });
  },

  // Resume; with `approve` (a pause reason) that safety pause is overridden.
  syncResume(approve) {
    return _syncInvoke('sync_resume', { approve: approve || null });
  },

  syncNow() {
    return _syncInvoke('sync_now');
  },

  // { files: [{ path, deleted_ms, device }] }, newest first.
  syncDeleted() {
    return _syncInvoke('sync_deleted');
  },

  // { versions: [{ id, path, dev, device, ts, mtime, size, deleted,
  // prev_path }], next }, newest first. `before` is the previous page's
  // `next`.
  syncHistory(rel, before, limit) {
    return _syncInvoke('sync_history', { rel, before: before || null, limit: limit || null });
  },

  // `version` is { path, dev, id }. Resolves to the version's text.
  syncReadVersion(version) {
    return _syncInvoke('sync_read_version', { version });
  },

  // Line diff from a version to the file as it is on disk now.
  syncDiff(rel, version) {
    return _syncInvoke('sync_diff', { rel, version });
  },

  syncRestore(rel, version) {
    return _syncInvoke('sync_restore', { rel, version });
  },

  syncRestoreDeleted(rel) {
    return _syncInvoke('sync_restore_deleted', { rel });
  },

  // The vault's sync status changed. Per-vault event, so it is heard on this
  // window only (listenThisWindow).
  onSyncStatus(cb) {
    return listenThisWindow('vault://sync-status', event => {
      if (typeof cb === 'function') cb(event && event.payload);
    });
  },
});
