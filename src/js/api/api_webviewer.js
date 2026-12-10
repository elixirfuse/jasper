/* ═══════════════════════════════════════════════════════
   JASPER UI — api_webviewer.js
   Tauri IPC wrappers for Web Viewer native child webviews.
   ═══════════════════════════════════════════════════════ */

'use strict';

Object.assign(api, {
  webviewerEnsure(label, url, x, y, width, height) {
    return window.__TAURI__.core.invoke('webviewer_ensure', { label, url, x, y, width, height })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerNavigate(label, url) {
    return window.__TAURI__.core.invoke('webviewer_navigate', { label, url })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerSetBounds(label, x, y, width, height) {
    return window.__TAURI__.core.invoke('webviewer_set_bounds', { label, x, y, width, height })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerSetVisible(label, visible) {
    return window.__TAURI__.core.invoke('webviewer_set_visible', { label, visible })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerClose(label) {
    return window.__TAURI__.core.invoke('webviewer_close', { label })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerNavAction(label, action) {
    return window.__TAURI__.core.invoke('webviewer_nav_action', { label, action })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerSetZoom(label, zoom) {
    return window.__TAURI__.core.invoke('webviewer_set_zoom', { label, zoom })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerClearData() {
    return window.__TAURI__.core.invoke('webviewer_clear_data')
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerOpenExternal(url) {
    return window.__TAURI__.core.invoke('webviewer_open_external', { url })
      .catch(err => { throw _normaliseError(err); });
  },
  webviewerFetchReader(url) {
    return window.__TAURI__.core.invoke('webviewer_fetch_reader', { url })
      .catch(err => { throw _normaliseError(err); });
  },
});
