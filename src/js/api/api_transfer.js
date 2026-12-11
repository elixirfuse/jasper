/* ═══════════════════════════════════════════════════════
   JASPER UI — api_transfer.js
   Tauri command & event wrappers for Vault & Note Export.
   Loaded right after api_publish.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

Object.assign(api, {
  transferListExportFormats() {
    return window.__TAURI__.core.invoke('transfer_list_export_formats')
      .catch(err => { throw _normaliseError(err); });
  },

  transferPickExportDestination(formatId, defaultName) {
    return window.__TAURI__.core.invoke('transfer_pick_export_destination', {
      formatId,
      defaultName: defaultName || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  transferRunExport(req) {
    return window.__TAURI__.core.invoke('transfer_run_export', { req })
      .catch(err => { throw _normaliseError(err); });
  },

  transferCancelExport() {
    return window.__TAURI__.core.invoke('transfer_cancel_export')
      .catch(err => { throw _normaliseError(err); });
  },

  transferRevealOutput() {
    return window.__TAURI__.core.invoke('transfer_reveal_output')
      .catch(err => { throw _normaliseError(err); });
  },

  transferSaveTextExport(defaultName, extension, content) {
    return window.__TAURI__.core.invoke('transfer_save_text_export', {
      defaultName,
      extension,
      content,
    }).catch(err => { throw _normaliseError(err); });
  },

  listenTransferProgress(cb) {
    if (typeof listenThisWindow === 'function') {
      return listenThisWindow('transfer://progress', event => {
        if (typeof cb === 'function') cb(event && event.payload);
      });
    }
    const ev = window.__TAURI__ && window.__TAURI__.event;
    if (!ev || typeof ev.listen !== 'function') return Promise.resolve(() => {});
    return ev.listen('transfer://progress', event => {
      if (typeof cb === 'function') cb(event && event.payload);
    });
  },
});
