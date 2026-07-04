/* ═══════════════════════════════════════════════════════
   JASPER UI — properties.js
   Metadata cache properties panel and backlinks views.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Backlink count (metadata cache, EH-0019) ───────────────
// Live backlink count for the active vault-backed file. Falls back to "0" and
// is hidden entirely for pathless/special tabs. Outside the Tauri runtime
// (headless tests) the count stays at its last value silently.
function updateBacklinkCount() {
  const el = $('backlink-count');
  if (!el) return;
  const tab = _activeTab();
  // Only real vault files have backlinks; graph/canvas/empty/pathless tabs show none.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    el.textContent = '0 backlinks';
    return;
  }
  if (!window.__TAURI__) return; // headless: leave default
  api.getBacklinks(tab.path)
    .then(hits => {
      const n = Array.isArray(hits) ? hits.length : 0;
      el.textContent = `${n} backlink${n !== 1 ? 's' : ''}`;
    })
    .catch(() => { /* transient; leave the previous count */ });
}

// ── Backlinks list (metadata cache, EH-0019 → right-sidedock) ──
// Singular global — populates #backlinks-list inside #right-panel with the
// active (focused) leaf's backlinks. Mirrors updateBacklinkCount()'s gating
// exactly (same active-tab resolution, same special-tab guards, same headless
// no-op) so the two stay in lockstep: the count in the footer and the list in
// the right dock always describe the same file. Each row carries data-path
// (source_path) + data-line (line_no) for the click-to-open delegation in
// events.js. Refreshes silently when the panel is collapsed — CSS just hides
// the DOM update, so opening the panel later is instant.
// Monotonic request token: rapid file switches fire overlapping getBacklinks
// calls, and without this a slow response for an old file could resolve LAST
// and overwrite the list (whose rows are clickable) with the wrong file's
// backlinks. Each render bumps the token; a resolving promise is dropped unless
// it's still the latest.
let _backlinksReqSeq = 0;
function renderBacklinksPanel() {
  const list = $('backlinks-list');
  if (!list) return;
  const tab = _activeTab();
  const seq = ++_backlinksReqSeq;
  // Same guard as updateBacklinkCount: no backlinks for non-vault/special tabs.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    list.innerHTML = '<div class="empty-state">Open a note to see backlinks</div>';
    return;
  }
  if (!window.__TAURI__) return; // headless: leave default
  api.getBacklinks(tab.path)
    .then(hits => {
      if (seq !== _backlinksReqSeq) return; // superseded by a newer render
      if (!Array.isArray(hits) || hits.length === 0) {
        list.innerHTML = '<div class="empty-state">No backlinks</div>';
        return;
      }
      const parts = [];
      for (const h of hits) {
        const file = _escapeHtml(_basename(h.source_path));
        const snippet = _escapeHtml(h.snippet || '');
        parts.push(
          `<div class="backlink-item" data-path="${_escapeHtml(h.source_path)}" data-line="${Number(h.line_no) || 0}">` +
          `<div class="backlink-file">${file}</div>` +
          (snippet ? `<div class="backlink-snippet">${snippet}</div>` : '') +
          `</div>`,
        );
      }
      list.innerHTML = parts.join('');
    })
    .catch(() => { /* transient; leave the previous list */ });
}

// Filename helper: basename without extension. 'notes/foo.md' → 'foo'.
// Used to derive a backlink row's display name from its source_path.
function _basename(path) {
  if (!path) return '';
  const slash = path.lastIndexOf('/');
  const file = slash >= 0 ? path.slice(slash + 1) : path;
  const dot = file.lastIndexOf('.');
  return dot > 0 ? file.slice(0, dot) : file;
}

// ── Properties panel (metadata cache, EH-0019) ─────────────
// Renders `leafId`'s (default: the focused leaf's) own active tab's
// frontmatter (key/value rows) and tag chips into that leaf's own
// .properties-panel, read from the metadata cache via api.getFileMetadata().
// Per-leaf (not a singular global): each pane can show a different file, so
// each pane's panel reflects that leaf's own active tab. Hidden entirely for
// non-vault / special / empty tabs and in headless tests.
function renderPropertiesPanel(leafId) {
  leafId = leafId || _activeLeaf().id;
  const panel = _leafEl(leafId, 'properties-panel');
  if (!panel) return;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  // Only real vault files carry metadata.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    panel.classList.add('hidden');
    panel.innerHTML = '';
    return;
  }
  if (!window.__TAURI__) { panel.classList.add('hidden'); return; } // headless
  api.getFileMetadata(tab.path)
    .then(meta => {
      _fillPropertiesPanel(panel, meta || {});
    })
    .catch(() => { /* transient: leave the panel as-is */ });
}

// Build the properties-panel DOM from a FileMetadataView.
// Exposed (no underscore) so the headless test can call it directly with a
// fixture object, independent of the Tauri bridge.
function _fillPropertiesPanel(panel, meta) {
  const fm = meta.frontmatter || null;
  const tags = Array.isArray(meta.tags) ? meta.tags : [];
  const hasFrontmatter = fm && Object.keys(fm).length > 0;
  if (!hasFrontmatter && tags.length === 0) {
    panel.classList.add('hidden');
    panel.innerHTML = '';
    return;
  }
  panel.classList.remove('hidden');

  const parts = [];
  if (hasFrontmatter) {
    parts.push('<div class="properties-rows">');
    for (const [key, value] of Object.entries(fm)) {
      // Values are plain strings from the cache; escape before injecting.
      const k = _escapeHtml(key);
      const v = _escapeHtml(String(value));
      parts.push(
        `<div class="property-row"><span class="property-key">${k}</span>` +
        `<span class="property-value">${v}</span></div>`,
      );
    }
    parts.push('</div>');
  }
  if (tags.length > 0) {
    parts.push('<div class="properties-tags">');
    for (const tag of tags) {
      parts.push(`<span class="property-tag">#${_escapeHtml(tag)}</span>`);
    }
    parts.push('</div>');
  }
  panel.innerHTML = parts.join('');
}

// _escapeHtml is defined once in file_tree.js (loads before this file).
