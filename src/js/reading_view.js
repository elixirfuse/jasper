/* ═══════════════════════════════════════════════════════
   JASPER UI — reading_view.js
   Reading-view rendering and markdown toggle helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Reading-view helpers ──────────────────────────────────
// Show an inert reading-view div with the rendered HTML for `tab`.
// Creates the div on first use; subsequent calls just update its innerHTML.
// The editor body is hidden but kept in the DOM so raw content is preserved.
//
// XSS: the backend already runs ammonia over the rendered markdown (parse.rs);
// this re-sanitizes with DOMPurify right before the innerHTML assignment as
// defense-in-depth (§8). Cache stores the raw backend HTML so the sanitize
// pass runs on every inject — never trust a cached, pre-sanitized string.
function _showReadingView(tab, leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.add('hidden');
  // Reading view renders HTML, not an editable editor — tear down CM6.
  unmountEditor(leafId);

  const editorContent = _leafEl(leafId, 'editor-content');
  let rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (!rv && editorContent) {
    rv = document.createElement('div');
    rv.className = 'reading-view-body';
    editorContent.appendChild(rv);
  }
  if (!rv) return;
  rv.classList.remove('hidden');

  // Use cached rendered HTML when available; otherwise fetch from backend.
  if (tab._renderedHtml != null) {
    rv.innerHTML = _sanitizeHtml(tab._renderedHtml);
    return;
  }

  rv.innerHTML = '<p class="reading-view-loading">Rendering…</p>';
  api.renderMarkdown(tab.path)
    .then(html => {
      tab._renderedHtml = html;
      // Only inject if this tab is still that leaf's active reading tab.
      const leaf = findNodeById(state.workspace.root, leafId);
      const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
      if (activeTab && activeTab.id === tab.id && activeTab.readingView) {
        rv.innerHTML = _sanitizeHtml(html);
      }
    })
    .catch(err => {
      rv.innerHTML = `<p class="reading-view-error">Render failed: ${_escapeHtml(String(err.message || err.code))}</p>`;
    });
}

// Defense-in-depth sanitize before innerHTML. DOMPurify is loaded from
// vendor/purify.min.js in index.html; if it's somehow missing (misconfigured
// serve, stripped vendor dir), fall back to escaping the whole string so the
// reading view degrades to visible-but-inert text rather than an uncaught
// ReferenceError leaving a blank panel.
function _sanitizeHtml(html) {
  if (typeof DOMPurify !== 'undefined' && DOMPurify && DOMPurify.sanitize) {
    return DOMPurify.sanitize(html);
  }
  return _escapeHtml(html);
}

// Restore the normal editable editor body for `leafId`; hide the reading-view overlay.
function _exitReadingView(leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.remove('hidden');

  const editorContent = _leafEl(leafId, 'editor-content');
  const rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (rv) rv.classList.add('hidden');
}

// Toggle reading view for the active tab and re-render. Called by the
// 'Toggle reading view' command (⌘E) in actions.js.
function toggleReadingView() {
  const tab = _activeTab();
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty') return;
  if (tab.path == null) return; // pathless tabs (e.g. Welcome) are not vault files

  tab.readingView = !tab.readingView;
  // Invalidate cached HTML so edits since last toggle are picked up.
  if (tab.readingView) tab._renderedHtml = null;
  renderEditorForActiveTab();
}

// _escapeHtml is defined once in file_tree.js (loads before this file).
