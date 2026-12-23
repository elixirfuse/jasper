/* ═══════════════════════════════════════════════════════
   JASPER UI — webviewer.js
   Web Viewer core plugin:
   - Native Tauri child-webview leaf view (`type: 'webviewer'`)
   - Bounds ResizeObserver + Overlay occlusion guard
   - Reader Mode (`ureq` + `ammonia`) + Save to Vault (`JasperTurndown`)
   - External link interception in editor & reading view
   ═══════════════════════════════════════════════════════ */

'use strict';

const _wvStates = new Map(); // leafId -> { label, url, title, mode, zoom, ro, vp, raf }
let _wvEventsBound = false;
let _wvOcclusionObserver = null;
let _wvOccluded = false;

// The page is a native view above the DOM, so anything that opens over the
// panes hides it. Matched by class, not id: many dialogs are built at runtime.
const _WV_OVERLAYS = '.modal-overlay, .transfer-overlay, .publish-overlay, .modal-container, '
  + '.slides-overlay, .image-lightbox, .context-menu, .plugin-menu';

function isWebViewerEnabled() {
  return !!(state.corePluginStates && state.corePluginStates['web-viewer']);
}

function resolveWebViewerInput(raw) {
  const trimmed = String(raw || '').trim();
  if (!trimmed || trimmed === 'about:blank') return 'about:blank';
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  if (!/\s/.test(trimmed) && (/^localhost(:\d+)?(\/|$)/i.test(trimmed) || /^[a-z0-9-]+(\.[a-z0-9-]+)+([:/?#].*)?$/i.test(trimmed))) {
    return 'https://' + trimmed;
  }
  const opts = typeof getWebViewerLocalOptions === 'function'
    ? getWebViewerLocalOptions()
    : { searchEngine: 'duckduckgo', customSearchEngine: '' };
  const tpl = opts.searchEngine === 'custom' && opts.customSearchEngine && opts.customSearchEngine.includes('%s')
    ? opts.customSearchEngine
    : ((typeof WV_SEARCH_ENGINES !== 'undefined' && WV_SEARCH_ENGINES[opts.searchEngine]?.url)
      || 'https://duckduckgo.com/?q=%s');
  return tpl.replace('%s', encodeURIComponent(trimmed));
}

function _wvAnyOverlayVisible() {
  // Never inside a pane or preview: rendered notes keep `class` and can name one.
  return Array.from(document.querySelectorAll(_WV_OVERLAYS))
    .some(el => !el.classList.contains('hidden') && el.style.display !== 'none'
      && !el.closest('.workspace-leaf, .page-preview'));
}

// Webview labels are app-wide while leaf ids restart in every window: without
// the window's label two windows shared one webview. webviewer.rs
// (validate_label) allows 56 characters of [A-Za-z0-9_-].
function _webViewerLabel(leafId) {
  let win = '';
  try { win = window.__TAURI__.window.getCurrentWindow().label; } catch (_) { /* no Tauri runtime */ }
  const safe = s => String(s).replace(/[^a-zA-Z0-9_-]/g, '_');
  return `wv-${safe(win || 'main')}-${safe(leafId)}`.slice(0, 56);
}

function _syncWebViewerOcclusion() {
  const occluded = _wvAnyOverlayVisible();
  if (occluded === _wvOccluded) return;
  _wvOccluded = occluded;
  for (const [leafId, st] of _wvStates) {
    if (!window.__TAURI__) continue;
    if (occluded) {
      api.webviewerSetVisible(st.label, false).catch(() => {});
    } else if (st.mode === 'webview' && _isWebViewerLeafActive(leafId)) {
      _syncWebViewerBounds(leafId);
      api.webviewerSetVisible(st.label, true).catch(() => {});
    }
  }
}

function _isWebViewerLeafActive(leafId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf) return false;
  const tab = leaf.tabs.find(t => t.id === leaf.activeTabId);
  return !!(tab && tab.type === 'webviewer');
}

function _ensureWebViewerObservers() {
  if (_wvEventsBound) return;
  _wvEventsBound = true;

  if (!_wvOcclusionObserver && typeof MutationObserver === 'function' && document.body) {
    _wvOcclusionObserver = new MutationObserver(() => _syncWebViewerOcclusion());
    _wvOcclusionObserver.observe(document.body, {
      attributes: true,
      attributeFilter: ['class', 'style'],
      childList: true,
      subtree: true,
    });
  }

  window.addEventListener('resize', () => {
    for (const leafId of _wvStates.keys()) _scheduleWebViewerBounds(leafId);
  });

  const ev = window.__TAURI__ && window.__TAURI__.event;
  if (ev && typeof ev.listen === 'function') {
    ev.listen('webviewer://navigated', event => {
      const p = event && event.payload;
      if (!p || !p.label) return;
      for (const [leafId, st] of _wvStates) {
        if (st.label === p.label) {
          st.url = p.url || st.url;
          _updateWebViewerTabState(leafId, st.url, st.title, st.mode);
          // st.title is still the previous page's; title-changed adds the real one.
          if (typeof addWebViewerHistoryItem === 'function') addWebViewerHistoryItem(st.url, '');
          break;
        }
      }
    });
    ev.listen('webviewer://title-changed', event => {
      const p = event && event.payload;
      if (!p || !p.label) return;
      for (const [leafId, st] of _wvStates) {
        if (st.label === p.label) {
          if (st.mode === 'reader') break;
          st.title = p.title || st.url || I18n.t('webviewer.new_tab');
          _updateWebViewerTabState(leafId, st.url, st.title, st.mode);
          if (typeof addWebViewerHistoryItem === 'function' && st.url) addWebViewerHistoryItem(st.url, p.title || '');
          break;
        }
      }
    });
  }
}

function _updateWebViewerTabState(leafId, url, title, mode) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (tab && tab.type === 'webviewer') {
    if (url !== undefined) tab.url = url;
    if (title) tab.title = title;
    if (mode) tab.webMode = mode;
    if (leaf.activeTabId === tab.id) {
      const addr = _leafEl(leafId, 'wv-address');
      if (addr && document.activeElement !== addr && url !== undefined) {
        addr.value = url === 'about:blank' ? '' : url;
      }
      const titleEl = _leafEl(leafId, 'active-file-title');
      if (titleEl) titleEl.textContent = tab.title || I18n.t('webviewer.new_tab');
      renderTabs(leafId);
      requestSaveWorkspace();
    }
  }
}

function _scheduleWebViewerBounds(leafId) {
  const st = _wvStates.get(leafId);
  if (!st || st.raf) return;
  st.raf = requestAnimationFrame(() => {
    st.raf = 0;
    _syncWebViewerBounds(leafId);
  });
}

function _syncWebViewerBounds(leafId) {
  const st = _wvStates.get(leafId);
  if (!st || st.mode !== 'webview' || _wvOccluded || !_isWebViewerLeafActive(leafId)) return;
  const vp = _leafEl(leafId, 'wv-viewport');
  if (!vp) return;
  const rect = vp.getBoundingClientRect();
  if (rect.width < 2 || rect.height < 2) return;
  if (window.__TAURI__) {
    api.webviewerEnsure(st.label, st.url || 'about:blank', rect.left, rect.top, rect.width, rect.height)
      .catch(err => console.warn('[webviewer] ensure failed:', err));
  }
}

function _applyWebViewerModeDom(leafId, mode) {
  const vp = _leafEl(leafId, 'wv-viewport');
  const reader = _leafEl(leafId, 'wv-reader');
  const blank = _leafEl(leafId, 'wv-blank');
  const readerBtn = _leafEl(leafId, 'wv-reader-btn');
  if (vp) vp.classList.toggle('hidden', mode !== 'webview');
  if (reader) reader.classList.toggle('hidden', mode !== 'reader');
  if (blank) blank.classList.toggle('hidden', mode !== 'blank');
  if (readerBtn) {
    readerBtn.classList.toggle('is-active', mode === 'reader');
    readerBtn.setAttribute('aria-pressed', String(mode === 'reader'));
  }
}

function _mountWebViewerLeaf(leafId, tab) {
  _ensureWebViewerObservers();
  const viewEl = _leafEl(leafId, 'view-webviewer');
  const editorContent = _leafEl(leafId, 'editor-content');
  const titleEl = _leafEl(leafId, 'active-file-title');
  editorContent?.classList.add('hidden');
  unmountEditor(leafId);
  if (typeof _teardownGraph === 'function') _teardownGraph(leafId);
  if (typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
  viewEl?.classList.remove('hidden');

  const label = _webViewerLabel(leafId);
  let st = _wvStates.get(leafId);
  if (!st) {
    st = { label, url: tab.url || 'about:blank', title: tab.title || I18n.t('webviewer.new_tab'), mode: tab.webMode || 'blank', zoom: 1.0, ro: null, vp: null, raf: 0 };
    _wvStates.set(leafId, st);
  } else {
    st.url = tab.url || 'about:blank';
    st.title = tab.title || I18n.t('webviewer.new_tab');
    st.mode = tab.webMode || (st.url && st.url !== 'about:blank' ? 'webview' : 'blank');
  }
  if (st.url && st.url !== 'about:blank' && st.mode === 'blank') st.mode = 'webview';
  if (titleEl) titleEl.textContent = st.title;

  const addr = _leafEl(leafId, 'wv-address');
  if (addr) addr.value = st.url && st.url !== 'about:blank' ? st.url : '';

  if (viewEl && !viewEl.dataset.wvBound) {
    viewEl.dataset.wvBound = '1';
    _bindWebViewerToolbar(leafId, viewEl);
  }

  // Never mount or navigate a native child webview (or fetch reader mode)
  // when the `web-viewer` core plugin is disabled.
  if (!isWebViewerEnabled()) {
    _applyWebViewerModeDom(leafId, 'blank');
    if (window.__TAURI__) api.webviewerSetVisible(st.label, false).catch(() => {});
    const blankEl = _leafEl(leafId, 'wv-blank');
    if (blankEl) {
      blankEl.innerHTML = `<div class="wv-blank-title">${_escapeHtml(I18n.t('webviewer.disabled_title') || 'Web Viewer is disabled')}</div>`
        + `<div class="wv-blank-desc">${_escapeHtml(I18n.t('webviewer.disabled_desc') || 'Enable the Web Viewer core plugin in Settings to load this tab.')}</div>`;
    }
    return;
  }

  // Restored from `.jasper/workspace.json`: require an explicit click before
  // making any outbound request or mounting a remote URL.
  if (tab._restored && st.url && st.url !== 'about:blank') {
    _applyWebViewerModeDom(leafId, 'blank');
    if (window.__TAURI__) api.webviewerSetVisible(st.label, false).catch(() => {});
    const blankEl = _leafEl(leafId, 'wv-blank');
    if (blankEl) {
      const targetUrl = st.url;
      const targetMode = st.mode === 'reader' ? 'reader' : 'webview';
      blankEl.innerHTML = `<div class="wv-blank-title">${_escapeHtml(st.title || I18n.t('webviewer.new_tab'))}</div>`
        + `<div class="wv-blank-desc">${_escapeHtml(targetUrl)}</div>`
        + `<button type="button" class="settings-btn primary" data-role="wv-load-restored">${_escapeHtml(I18n.t('webviewer.load_page') || 'Load page')}</button>`;
      blankEl.querySelector('[data-role="wv-load-restored"]')?.addEventListener('click', () => {
        tab._restored = false;
        st.mode = targetMode;
        _mountWebViewerLeaf(leafId, tab);
      });
    }
    return;
  }

  const vp = _leafEl(leafId, 'wv-viewport');
  if (vp && st.vp !== vp && typeof ResizeObserver === 'function') {
    if (st.ro) { st.ro.disconnect(); st.ro = null; }
    st.vp = vp;
    st.ro = new ResizeObserver(() => _scheduleWebViewerBounds(leafId));
    st.ro.observe(vp);
  }

  _applyWebViewerModeDom(leafId, st.mode);
  if (st.mode === 'reader' && st.url && st.url !== 'about:blank') {
    _enterWebViewerReaderMode(leafId, st);
  } else if (st.mode === 'webview') {
    _scheduleWebViewerBounds(leafId);
  } else {
    if (window.__TAURI__) api.webviewerSetVisible(st.label, false).catch(() => {});
    setTimeout(() => addr?.focus(), 60);
  }
}

function _bindWebViewerToolbar(leafId, viewEl) {
  const getState = () => _wvStates.get(leafId);
  const on = (role, fn) => viewEl.querySelector(`[data-role="${role}"]`)?.addEventListener('click', fn);

  on('wv-back', () => { const s = getState(); if (s && window.__TAURI__) api.webviewerNavAction(s.label, 'back').catch(() => {}); });
  on('wv-forward', () => { const s = getState(); if (s && window.__TAURI__) api.webviewerNavAction(s.label, 'forward').catch(() => {}); });
  on('wv-reload', () => { const s = getState(); if (s && window.__TAURI__) api.webviewerNavAction(s.label, 'reload').catch(() => {}); });
  on('wv-reader-btn', () => { toggleActiveWebViewerReader(leafId); });
  on('wv-save-btn', () => { saveActiveWebViewerToVault(leafId); });
  on('wv-ext-btn', () => {
    const s = getState();
    if (s && s.url && s.url !== 'about:blank' && window.__TAURI__) {
      api.webviewerOpenExternal(s.url).catch(err => showToast(String(err)));
    }
  });
  on('wv-zoom-out', () => zoomActiveWebViewer(-0.1, leafId));
  on('wv-zoom-in', () => zoomActiveWebViewer(0.1, leafId));

  const addr = viewEl.querySelector('[data-role="wv-address"]');
  addr?.addEventListener('keydown', e => {
    if (e.key !== 'Enter') return;
    e.preventDefault();
    const resolved = resolveWebViewerInput(addr.value);
    navigateWebViewerLeaf(leafId, resolved);
    addr.blur();
  });
}

function navigateWebViewerLeaf(leafId, url) {
  const st = _wvStates.get(leafId);
  if (!st) return;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (tab) tab._restored = false;
  st.url = url || 'about:blank';
  st.mode = st.url === 'about:blank' ? 'blank' : 'webview';
  _applyWebViewerModeDom(leafId, st.mode);
  _updateWebViewerTabState(leafId, st.url, st.url === 'about:blank' ? I18n.t('webviewer.new_tab') : st.url, st.mode);
  if (st.mode === 'webview') {
    if (typeof addWebViewerHistoryItem === 'function') addWebViewerHistoryItem(st.url, '');
    _scheduleWebViewerBounds(leafId);
  } else if (window.__TAURI__) {
    api.webviewerSetVisible(st.label, false).catch(() => {});
  }
}

async function _enterWebViewerReaderMode(leafId, st) {
  const readerEl = _leafEl(leafId, 'wv-reader');
  if (!st || !st.url || st.url === 'about:blank') {
    showToast(I18n.t('webviewer.no_page'));
    return;
  }
  st.mode = 'reader';
  _applyWebViewerModeDom(leafId, 'reader');
  _updateWebViewerTabState(leafId, st.url, st.title, 'reader');
  if (window.__TAURI__) api.webviewerSetVisible(st.label, false).catch(() => {});
  if (readerEl) readerEl.innerHTML = `<p class="empty-state">${_escapeHtml(I18n.t('webviewer.loading_reader'))}</p>`;
  // `st` belongs to the pane, not the tab. While the page loads the pane can
  // show another web tab, which must not get this answer.
  const activeTabId = () => findNodeById(state.workspace.root, leafId)?.activeTabId;
  const tabId = activeTabId();
  const url = st.url;
  const isStale = () => st.mode !== 'reader' || st.url !== url
    || _wvStates.get(leafId) !== st || activeTabId() !== tabId;
  try {
    const page = await api.webviewerFetchReader(url);
    if (isStale()) return;
    st.title = page.title || st.title;
    _updateWebViewerTabState(leafId, page.url || st.url, st.title, 'reader');
    if (readerEl) {
      const clean = window.DOMPurify
        ? window.DOMPurify.sanitize(page.html, { ALLOW_DATA_ATTR: false })
        : _escapeHtml(page.html);
      readerEl.innerHTML = `<h1>${_escapeHtml(st.title)}</h1>` + clean;
    }
  } catch (err) {
    if (isStale()) return;
    if (readerEl) readerEl.innerHTML = `<p class="empty-state">${_escapeHtml(I18n.t('webviewer.reader_failed'))}</p>`;
  }
}

function toggleActiveWebViewerReader(leafIdOpt) {
  const leafId = leafIdOpt || (typeof _activeLeaf === 'function' ? _activeLeaf()?.id : null);
  const st = leafId ? _wvStates.get(leafId) : null;
  if (!st) return;
  if (st.mode === 'reader') {
    st.mode = st.url && st.url !== 'about:blank' ? 'webview' : 'blank';
    _applyWebViewerModeDom(leafId, st.mode);
    _updateWebViewerTabState(leafId, st.url, st.title, st.mode);
    if (st.mode === 'webview') _scheduleWebViewerBounds(leafId);
  } else {
    _enterWebViewerReaderMode(leafId, st);
  }
}

function focusActiveWebViewerAddressBar() {
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  const addr = leaf ? _leafEl(leaf.id, 'wv-address') : null;
  if (addr) { addr.focus(); addr.select(); }
}

function zoomActiveWebViewer(delta, leafIdOpt) {
  const leafId = leafIdOpt || (typeof _activeLeaf === 'function' ? _activeLeaf()?.id : null);
  const st = leafId ? _wvStates.get(leafId) : null;
  if (!st) return;
  st.zoom = delta === null ? 1.0 : Math.min(3.0, Math.max(0.5, Number((st.zoom + delta).toFixed(2))));
  if (window.__TAURI__) api.webviewerSetZoom(st.label, st.zoom).catch(() => {});
}

async function saveActiveWebViewerToVault(leafIdOpt) {
  const leafId = leafIdOpt || (typeof _activeLeaf === 'function' ? _activeLeaf()?.id : null);
  const st = leafId ? _wvStates.get(leafId) : null;
  if (!st || !st.url || st.url === 'about:blank') {
    showToast(I18n.t('webviewer.no_page'));
    return null;
  }
  try {
    const page = await api.webviewerFetchReader(st.url);
    const mdBody = typeof window.JasperTurndown === 'function'
      ? window.JasperTurndown(page.html)
      : page.html;
    const baseTitle = String(page.title || 'Web Clip').replace(/[\\/:*?"<>|]/g, '').trim() || 'Web Clip';
    const vc = state.vaultConfig || {};
    const folder = typeof vc.webviewer_markdown_folder === 'string'
      ? vc.webviewer_markdown_folder.trim().replace(/^\/+|\/+$/g, '')
      : '';
    const prefix = folder ? folder + '/' : '';
    let candidate = `${prefix}${baseTitle}.md`;
    let n = 1;
    while (VAULT.some(f => f.type === 'file' && f.rel_path.toLowerCase() === candidate.toLowerCase())) {
      candidate = `${prefix}${baseTitle} ${n++}.md`;
    }
    const content = `---\nsource: "${String(page.url || st.url).replace(/"/g, '\\"')}"\n---\n\n# ${baseTitle}\n\n${mdBody}\n`;
    // create_note needs the parent folder, and create_folder makes one level.
    const parts = folder.split('/').filter(Boolean);
    for (let i = 1; i <= parts.length; i++) {
      try { await api.createFolder(parts.slice(0, i).join('/')); }
      catch (e) { if (!e || e.code !== 'AlreadyExists') throw e; }
    }
    await api.createNote(candidate, content);
    if (typeof reloadVaultTree === 'function') await reloadVaultTree();
    openFileInEditor(displayName(candidate), candidate, null, { newTab: true });
    showToast(I18n.t('webviewer.saved_note', { path: candidate }));
    return candidate;
  } catch (err) {
    showToast(I18n.t('webviewer.save_failed'));
    return null;
  }
}

function openUrlInWebViewer(url, opts) {
  if (!isWebViewerEnabled()) return null;
  const resolved = resolveWebViewerInput(url);
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  if (!leaf) return null;
  const id = _nextWorkspaceId('tab-wv');
  const title = resolved === 'about:blank' ? I18n.t('webviewer.new_tab') : resolved;
  const tab = {
    id,
    title,
    type: 'webviewer',
    icon: 'webviewer',
    url: resolved,
    webMode: resolved === 'about:blank' ? 'blank' : 'webview',
  };
  if (opts && opts.newTab === false && leaf.tabs.length) {
    const active = leaf.tabs.find(t => t.id === leaf.activeTabId);
    if (active && active.type === 'webviewer') {
      navigateWebViewerLeaf(leaf.id, resolved);
      return active;
    }
  }
  leaf.tabs.push(tab);
  leaf.activeTabId = id;
  renderTabs(leaf.id);
  renderEditorForActiveTab(leaf.id);
  requestSaveWorkspace();
  return tab;
}

function openWebViewerHome() {
  const opts = typeof getWebViewerLocalOptions === 'function' ? getWebViewerLocalOptions() : {};
  return openUrlInWebViewer(opts.homepage || 'about:blank', { newTab: true });
}

function openWebViewerSearchPrompt() {
  if (!isWebViewerEnabled()) return;
  const activeTab = typeof _activeTab === 'function' ? _activeTab() : null;
  if (!activeTab || activeTab.type !== 'webviewer') {
    openUrlInWebViewer('about:blank', { newTab: true });
  }
  setTimeout(() => focusActiveWebViewerAddressBar(), 60);
}

function openWebViewerHistoryPanel() {
  if (!isWebViewerEnabled()) return;
  setLeftPanel(true);
  state.activePanel = 'webviewer-history';
  $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
  document.querySelector('.header-icon[data-panel="webviewer-history"]')?.classList.add('active');
  $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
  $('panel-webviewer-history')?.classList.add('active');
  if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
}

function hideWebViewerLeaf(leafId) {
  const st = _wvStates.get(leafId);
  if (st && window.__TAURI__) api.webviewerSetVisible(st.label, false).catch(() => {});
}

function disposeWebViewerLeaf(leafId) {
  const st = _wvStates.get(leafId);
  if (!st) return;
  if (st.ro) { st.ro.disconnect(); st.ro = null; }
  st.vp = null;
  if (st.raf) { cancelAnimationFrame(st.raf); st.raf = 0; }
  if (window.__TAURI__) api.webviewerClose(st.label).catch(() => {});
  _wvStates.delete(leafId);
}

function disposeAllWebViewers() {
  for (const leafId of [..._wvStates.keys()]) disposeWebViewerLeaf(leafId);
}

// Intercept external http(s) clicks in Reading View when Web Viewer is enabled.
document.addEventListener('click', e => {
  if (!isWebViewerEnabled()) return;
  if (state.vaultConfig && state.vaultConfig.webviewer_open_external_urls === false) return;
  const a = e.target && e.target.closest && e.target.closest('.reading-view-body a[href]');
  if (!a) return;
  const href = a.getAttribute('href') || '';
  if (!/^https?:\/\//i.test(href)) return;
  e.preventDefault();
  e.stopPropagation();
  openUrlInWebViewer(href, { newTab: true });
});

if (typeof registerView === 'function') {
  registerView('webviewer', {
    mount(leafId, tab) { _mountWebViewerLeaf(leafId, tab); },
    unmount(leafId) { hideWebViewerLeaf(leafId); },
    icon: '<svg class="tab-icon" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/><line x1="2" y1="12" x2="22" y2="12"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/></svg>',
  });
}
