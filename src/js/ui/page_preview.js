/* ═══════════════════════════════════════════════════════
   JASPER UI — page_preview.js
   Page Preview core plugin: hover an internal link to see the target note
   rendered in a popover. Reading view (and links inside an open preview)
   preview on plain hover; the editor previews on Mod+hover (Cmd on macOS,
   Ctrl elsewhere), matching Obsidian's default.

   Rendering reuses the reading-view pipeline: api.renderMarkdown (ammonia on
   the backend) -> _sanitizeHtml (DOMPurify) -> _rewriteMediaSrcs ->
   runPostProcessors. Popovers stack (a link inside a preview opens a child
   preview) up to PAGE_PREVIEW_MAX_DEPTH.

   Load order: after reading_view.js (_sanitizeHtml, _rewriteMediaSrcs) and
   postprocessors.js; setupPagePreview() is called from bindEvents.
   ═══════════════════════════════════════════════════════ */

'use strict';

const PAGE_PREVIEW_SHOW_DELAY_MS = 300;
const PAGE_PREVIEW_HIDE_DELAY_MS = 300;
const PAGE_PREVIEW_MAX_DEPTH = 3;

// Open popovers, outermost first: { el, anchor, target, fromEditor }.
// fromEditor is noted at open time: CM6 replaces the line that is the anchor.
const _previewStack = [];
// Timer ids, 0 when none is pending.
let _previewShowTimer = 0;
let _previewShowFromEditor = false;
let _previewHideTimer = 0;
let _previewSeq = 0;

function _pagePreviewEnabled() {
  const states = state.corePluginStates;
  return !states || states['page-preview'] !== false;
}

// Pure: classify an anchor's link target. Returns { target, subpath } for an
// internal link, or null for external/fragment-only links. `href` values from
// the renderer are vault-relative paths for resolved links; unresolved ones
// carry data-wikilink. Exposed for headless tests.
function _previewTargetFromAnchor(a) {
  if (!a || typeof a.getAttribute !== 'function') return null;
  let raw = a.getAttribute('data-wikilink');
  if (!raw) {
    raw = a.getAttribute('href');
    if (!raw || raw === '#' || raw.startsWith('#')) return null;
    // Any scheme (http:, mailto:, jasper-vault:, obsidian:) is not a note.
    if (/^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.startsWith('//')) return null;
    try { raw = decodeURIComponent(raw); } catch (_) { /* keep raw */ }
  }
  return _splitPreviewTarget(raw);
}

// Pure: '[[Note#Heading|alias]]' body -> { target: 'Note', subpath: 'Heading' }.
function _splitPreviewTarget(raw) {
  if (typeof raw !== 'string') return null;
  let s = raw.split(/\\?\|/)[0].trim(); // `\|` is how a table writes the pipe
  let subpath = '';
  const hash = s.indexOf('#');
  if (hash >= 0) { subpath = s.slice(hash + 1).trim(); s = s.slice(0, hash).trim(); }
  if (!s) return null;
  return { target: s, subpath };
}

// Backend resolver is the single source of truth: it honors an exact
// vault-relative path (renderer hrefs) and stem/alias wikilink forms alike.
async function _resolvePreviewPath(target, source) {
  try { return await api.resolveWikilink(target, source); } catch (_) { return null; }
}

function _cancelPreviewTimers() {
  clearTimeout(_previewShowTimer);
  clearTimeout(_previewHideTimer);
  _previewShowTimer = _previewHideTimer = 0;
}

function _schedulePreview(anchor, link) {
  if (!_pagePreviewEnabled() || !link) return;
  _cancelPreviewTimers();
  _previewShowFromEditor = _inEditorText(anchor);
  _previewShowTimer = setTimeout(() => { _previewShowTimer = 0; openPagePreview(anchor, link); }, PAGE_PREVIEW_SHOW_DELAY_MS);
}

function _scheduleHidePreviews() {
  _cancelPreviewTimers();
  _previewHideTimer = setTimeout(() => {
    _previewHideTimer = 0;
    // Keep every popover that still has the pointer over it (or over its
    // anchor); close the ones above it.
    let keep = -1;
    for (let i = _previewStack.length - 1; i >= 0; i--) {
      const p = _previewStack[i];
      if (p.el.matches(':hover') || (p.anchor && p.anchor.isConnected && p.anchor.matches(':hover'))) { keep = i; break; }
    }
    closePagePreviews(keep + 1);
    // Closed: the same editor link may open again.
    if (!_previewStack.length) _lastEditorLinkKey = null;
  }, PAGE_PREVIEW_HIDE_DELAY_MS);
}

// Close popovers from `fromIndex` upward (0 = all).
function closePagePreviews(fromIndex) {
  const from = Math.max(0, fromIndex | 0);
  while (_previewStack.length > from) {
    const p = _previewStack.pop();
    p.el.remove();
    p.onClose?.();
  }
}

// `onOpen` gets the stack entry; its `onClose` runs when the box goes away
// (obsidian/hover_popover.js).
async function openPagePreview(anchor, link, onOpen) {
  if (!window.__TAURI__) return;
  // Depth = 1 + the popover the anchor lives in (or 0 for page anchors).
  const parentIdx = _previewStack.findIndex(p => p.el.contains(anchor));
  const depth = parentIdx + 1;
  if (depth >= PAGE_PREVIEW_MAX_DEPTH) return;
  closePagePreviews(depth);
  const seq = ++_previewSeq;
  const path = await _resolvePreviewPath(link.target, link.source);
  if (seq !== _previewSeq || !anchor.isConnected) return;

  const el = document.createElement('div');
  el.className = 'page-preview';
  el.setAttribute('role', 'tooltip');
  const body = document.createElement('div');
  body.className = 'page-preview-body reading-view-body';
  el.appendChild(body);
  document.body.appendChild(el);
  const entry = { el, anchor, target: link.target, fromEditor: _inEditorText(anchor) };
  _previewStack.push(entry);
  onOpen?.(entry);
  if (!el.isConnected) return;
  _positionPreview(el, anchor);

  if (!path) {
    body.innerHTML = `<div class="empty-state">${_escapeHtml(I18n.t('page_preview.not_found', { name: link.target }))}</div>`;
    return;
  }
  body.innerHTML = `<p class="reading-view-loading">${_escapeHtml(I18n.t('page_preview.loading'))}</p>`;
  try {
    const html = await api.renderMarkdown(path);
    if (seq !== _previewSeq || !el.isConnected) return;
    body.innerHTML = _sanitizeHtml(html);
    body.dataset.path = path;
    await _rewriteMediaSrcs(body);
    if (el.isConnected && typeof runPostProcessors === 'function') await runPostProcessors(body, path);
    if (link.subpath) _scrollPreviewToHeading(body, link.subpath);
    _positionPreview(el, anchor);
  } catch (err) {
    body.innerHTML = `<p class="reading-view-error">${_escapeHtml(String(err && (err.message || err.code) || err))}</p>`;
  }
}

function _scrollPreviewToHeading(body, subpath) {
  const want = _headingLinkKey(subpath.split('#').pop());
  if (!want) return; // `^block`: names no heading
  for (const h of body.querySelectorAll('h1,h2,h3,h4,h5,h6')) {
    if (_headingLinkKey(h.textContent) === want) { body.scrollTop = h.offsetTop - 8; return; }
  }
}

// Place below the anchor, flip above when there is no room, clamp to the
// viewport horizontally (same clamp rules as the tooltip positioner).
function _positionPreview(el, anchor) {
  const r = anchor.getBoundingClientRect();
  const vw = window.innerWidth, vh = window.innerHeight;
  const w = el.offsetWidth, h = el.offsetHeight;
  let top = r.bottom + 6;
  if (top + h > vh - 8 && r.top - h - 6 >= 8) top = r.top - h - 6;
  const left = Math.max(8, Math.min(r.left, vw - w - 8));
  el.style.left = left + 'px';
  el.style.top = Math.max(8, top) + 'px';
}

// Find the [[wikilink]] under the pointer in a CM6 editor leaf.
function _editorLinkAt(e) {
  const leafEl = e.target.closest && e.target.closest('.workspace-leaf');
  const handle = leafEl && typeof getEditorHandle === 'function' ? getEditorHandle(leafEl.dataset.leafId) : null;
  if (!handle || typeof handle.wikilinkAt !== 'function') return null;
  const raw = handle.wikilinkAt(e.clientX, e.clientY);
  const link = raw ? _splitPreviewTarget(raw) : null;
  // A `../` link starts at the folder of the note in this pane.
  const leaf = link && typeof findNodeById === 'function' ? findNodeById(state.workspace.root, leafEl.dataset.leafId) : null;
  if (leaf) link.source = leaf.tabs.find(t => t.id === leaf.activeTabId)?.path;
  return link;
}

let _lastEditorLinkKey = null;

function _inEditorText(el) {
  return !!(el && el.closest && el.closest('.cm-content'));
}

// The pointer is on no editor link: hide a preview the editor opened, or stop
// one it is about to open. Called on every such mousemove, because a hide that
// fires while the pointer is still on the anchor (the whole text line) keeps
// the preview, and nothing else would look again once it has left the line.
function _hideEditorPreview() {
  if (_previewHideTimer) return;
  // A pending show for another link replaces the open preview by itself.
  if (_previewShowTimer ? _previewShowFromEditor
    : _previewStack.length && _previewStack[0].fromEditor) _scheduleHidePreviews();
}

function setupPagePreview() {
  document.addEventListener('mouseover', e => {
    const a = e.target.closest && e.target.closest('.reading-view-body a, .page-preview a');
    if (!a) return;
    const link = _previewTargetFromAnchor(a);
    if (link) _schedulePreview(a, link);
  });
  document.addEventListener('mouseout', e => {
    if (e.target.closest && e.target.closest('.reading-view-body a, .page-preview')) _scheduleHidePreviews();
  });
  // Editor: Mod+hover. A synthetic anchor (the hovered text line) positions
  // the popover; re-scheduling is skipped while the pointer stays on the
  // same link so the delay isn't reset by every mousemove.
  document.addEventListener('mousemove', e => {
    if (!_inEditorText(e.target)) {
      // A popover minds its own pointer (mouseout above).
      if (!(e.target.closest && e.target.closest('.page-preview'))) _hideEditorPreview();
      return;
    }
    const link = (e.metaKey || e.ctrlKey) ? _editorLinkAt(e) : null;
    const key = link ? link.target + '#' + link.subpath : null;
    if (link && key !== _lastEditorLinkKey) _schedulePreview(e.target.closest('.cm-line') || e.target, link);
    else if (!link) _hideEditorPreview();
    _lastEditorLinkKey = key;
  });
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && _previewStack.length) closePagePreviews(0);
  });
  // Clicking a link inside a preview opens the note (and closes previews).
  document.addEventListener('click', e => {
    const a = e.target.closest && e.target.closest('.page-preview a');
    if (!a) return;
    const link = _previewTargetFromAnchor(a);
    if (!link) return;
    e.preventDefault();
    closePagePreviews(0);
    _resolvePreviewPath(link.target).then(path => {
      if (path) openFileInEditor(_basename(path), path);
    });
  });
}
