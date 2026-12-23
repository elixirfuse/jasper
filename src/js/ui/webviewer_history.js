/* ═══════════════════════════════════════════════════════
   JASPER UI — webviewer_history.js
   Local web-viewer history store (1,000 entry cap) and
   `webviewer-history` sidebar view registration.
   ═══════════════════════════════════════════════════════ */

'use strict';

const WV_HISTORY_KEY = 'jasper.webviewer.history';
const WV_HISTORY_MAX = 1000;

function getWebViewerHistory() {
  try {
    const raw = localStorage.getItem(WV_HISTORY_KEY);
    const list = raw ? JSON.parse(raw) : [];
    return Array.isArray(list) ? list : [];
  } catch (_) {
    return [];
  }
}

function _saveWebViewerHistory(list) {
  try {
    localStorage.setItem(WV_HISTORY_KEY, JSON.stringify(list));
  } catch (_) {}
}

function addWebViewerHistoryItem(url, title) {
  if (!url || url === 'about:blank') return getWebViewerHistory();
  const list = getWebViewerHistory();
  if (list.length > 0 && list[0].url === url) {
    if (title && list[0].title !== title) {
      list[0].title = title;
      _saveWebViewerHistory(list);
      _refreshWebViewerHistorySidebar();
    }
    return list;
  }
  const entry = {
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    url: String(url),
    title: String(title || ''),
    accessTs: Date.now(),
  };
  list.unshift(entry);
  if (list.length > WV_HISTORY_MAX) list.length = WV_HISTORY_MAX;
  _saveWebViewerHistory(list);
  _refreshWebViewerHistorySidebar();
  return list;
}

function removeWebViewerHistoryItem(id) {
  const next = getWebViewerHistory().filter(item => item.id !== id);
  _saveWebViewerHistory(next);
  _refreshWebViewerHistorySidebar();
  return next;
}

function clearWebViewerHistory() {
  _saveWebViewerHistory([]);
  _refreshWebViewerHistorySidebar();
}

function _refreshWebViewerHistorySidebar() {
  if (typeof refreshSidebarViews === 'function') {
    try { refreshSidebarViews(); } catch (_) {}
  }
}

function _renderWebViewerHistorySidebar(body) {
  const items = getWebViewerHistory();
  if (!items.length) {
    body.innerHTML = `<div class="empty-state" data-i18n-text="webviewer.history_empty">${_escapeHtml(I18n.t('webviewer.history_empty'))}</div>`;
    return;
  }
  body.innerHTML = items.map(it => {
    const title = it.title || it.url;
    return `<div class="sidebar-view-item wv-history-item" role="button" tabindex="0" data-wv-hist-id="${_escapeHtml(it.id)}" data-wv-url="${_escapeHtml(it.url)}">` +
      `<div class="wv-history-title">${_escapeHtml(title)}</div>` +
      `<div class="wv-history-url">${_escapeHtml(it.url)}</div>` +
      `</div>`;
  }).join('');

  body.querySelectorAll('.wv-history-item').forEach(row => {
    row.addEventListener('click', e => {
      const url = row.dataset.wvUrl;
      if (url && typeof openUrlInWebViewer === 'function') {
        openUrlInWebViewer(url, { newTab: !!(e.metaKey || e.ctrlKey) });
      }
    });
    row.addEventListener('keydown', e => {
      if (e.key !== 'Enter' && e.key !== ' ') return;
      e.preventDefault();
      const url = row.dataset.wvUrl;
      if (url && typeof openUrlInWebViewer === 'function') {
        openUrlInWebViewer(url, { newTab: !!(e.metaKey || e.ctrlKey) });
      }
    });
    row.addEventListener('contextmenu', e => {
      e.preventDefault();
      e.stopPropagation();
      const id = row.dataset.wvHistId;
      const url = row.dataset.wvUrl;
      if (typeof showContextMenu === 'function') {
        showContextMenu(e.clientX, e.clientY, [
          {
            label: I18n.t('webviewer.copy_url'),
            action: () => { try { navigator.clipboard?.writeText(url); } catch (_) {} },
          },
          {
            label: I18n.t('webviewer.remove_history'),
            danger: true,
            action: () => removeWebViewerHistoryItem(id),
          },
        ]);
      }
    });
  });
}

if (typeof registerSidebarView === 'function') {
  registerSidebarView({
    id: 'webviewer-history',
    titleKey: 'webviewer.history_title',
    icon: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>',
    pluginId: 'web-viewer',
    defaultSide: 'left',
    followsFile: false,
    render(body) {
      _renderWebViewerHistorySidebar(body);
    },
    tools: [
      {
        action: 'webviewer-clear-history',
        titleKey: 'webviewer.clear_history_btn',
        icon: '<svg viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14H6L5 6"/><path d="M10 11v6"/><path d="M14 11v6"/></svg>',
      },
    ],
  });
}

document.addEventListener('click', e => {
  const btn = e.target && e.target.closest && e.target.closest('[data-action="webviewer-clear-history"]');
  if (btn) {
    e.stopPropagation();
    clearWebViewerHistory();
  }
});
