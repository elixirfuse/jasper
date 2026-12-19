/* ═══════════════════════════════════════════════════════
   JASPER UI — image_lightbox.js
   Fullscreen image viewer for reading-view images (Obsidian 1.13 parity):
   click an image -> overlay with filename, prev/next across the note's
   images, drag-to-pan, wheel/pinch/+/-/0 zoom, Escape/backdrop to close.
   ═══════════════════════════════════════════════════════ */

'use strict';

// One overlay for the whole window: only one lightbox can be visible at a
// time, so module-scope state is correct here (unlike per-leaf view state).
// `images` holds the live <img> nodes of the note the click came from; their
// `src` is already the rewritten jasper-vault:// URL, reused as-is (no new
// fetch path, no CSP change).
const _lb = {
  el: null, img: null, title: null, counter: null, zoomLabel: null,
  images: [], index: 0, scale: 1, tx: 0, ty: 0,
  restoreFocus: null, drag: null, onKey: null, suppressClick: false,
};
const _LB_MIN = 0.1, _LB_MAX = 10, _LB_STEP = 1.25;

const _LB_ICONS = {
  prev: '<svg viewBox="0 0 24 24" aria-hidden="true"><polyline points="15 18 9 12 15 6"/></svg>',
  next: '<svg viewBox="0 0 24 24" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg>',
  zoomIn: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16" y2="16"/><line x1="11" y1="8" x2="11" y2="14"/><line x1="8" y1="11" x2="14" y2="11"/></svg>',
  zoomOut: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16" y2="16"/><line x1="8" y1="11" x2="14" y2="11"/></svg>',
  close: '<svg viewBox="0 0 24 24" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>',
};

function _lbT(key, vars) {
  return (typeof I18n !== 'undefined' && I18n.t) ? I18n.t(key, vars) : key;
}

function _lbButton(cls, action, labelKey, icon) {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = 'image-lightbox-btn ' + cls;
  b.dataset.lbAction = action;
  b.dataset.lbLabel = labelKey;
  b.innerHTML = icon; // trusted constant SVG only, never vault text
  return b;
}

// Build the overlay once. All vault-derived text (filename, alt) is set via
// textContent / setAttribute later, never interpolated into innerHTML.
function _lbBuild() {
  if (_lb.el) return _lb.el;
  const el = document.createElement('div');
  el.className = 'image-lightbox hidden';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.dataset.lbLabel = 'lightbox.dialog_label';

  const header = document.createElement('div');
  header.className = 'image-lightbox-header';
  _lb.title = document.createElement('span');
  _lb.title.className = 'image-lightbox-title';
  _lb.counter = document.createElement('span');
  _lb.counter.className = 'image-lightbox-counter';
  _lb.counter.setAttribute('aria-live', 'polite');
  const tools = document.createElement('div');
  tools.className = 'image-lightbox-tools';
  _lb.zoomLabel = _lbButton('image-lightbox-zoom-reset', 'reset', 'lightbox.zoom_reset', '');
  tools.append(
    _lbButton('image-lightbox-zoom-out', 'zoom-out', 'lightbox.zoom_out', _LB_ICONS.zoomOut),
    _lb.zoomLabel,
    _lbButton('image-lightbox-zoom-in', 'zoom-in', 'lightbox.zoom_in', _LB_ICONS.zoomIn),
    _lbButton('image-lightbox-close', 'close', 'lightbox.close', _LB_ICONS.close),
  );
  header.append(_lb.title, _lb.counter, tools);

  const stage = document.createElement('div');
  stage.className = 'image-lightbox-stage';
  _lb.img = document.createElement('img');
  _lb.img.className = 'image-lightbox-img';
  _lb.img.draggable = false;
  stage.appendChild(_lb.img);

  el.append(
    header,
    stage,
    _lbButton('image-lightbox-prev', 'prev', 'lightbox.prev', _LB_ICONS.prev),
    _lbButton('image-lightbox-next', 'next', 'lightbox.next', _LB_ICONS.next),
  );
  el.addEventListener('click', _lbOnClick);
  stage.addEventListener('wheel', _lbOnWheel, { passive: false });
  stage.addEventListener('pointerdown', _lbOnPointerDown);
  stage.addEventListener('pointermove', _lbOnPointerMove);
  stage.addEventListener('pointerup', _lbOnPointerUp);
  stage.addEventListener('pointercancel', _lbOnPointerUp);
  document.body.appendChild(el);
  _lb.el = el;
  return el;
}

// Re-applied on every open so a language switch since the last open shows.
function _lbApplyLabels() {
  _lb.el.setAttribute('aria-label', _lbT('lightbox.dialog_label'));
  _lb.el.querySelectorAll('[data-lb-label]').forEach(b => {
    if (b === _lb.el) return;
    const label = _lbT(b.dataset.lbLabel);
    b.setAttribute('aria-label', label);
    b.setAttribute('title', label);
  });
}

// Display name from the (rewritten) src: last path segment, query/hash
// stripped, percent-decoded. Falls back to the raw segment on bad escapes.
function _lbFileName(src) {
  const seg = String(src || '').split(/[?#]/)[0].split('/').pop() || '';
  try { return decodeURIComponent(seg); } catch (_e) { return seg; }
}

function _lbApplyTransform() {
  _lb.img.style.transform = `translate(${_lb.tx}px, ${_lb.ty}px) scale(${_lb.scale})`;
  _lb.zoomLabel.textContent = Math.round(_lb.scale * 100) + '%';
  _lb.el.classList.toggle('is-zoomed', _lb.scale !== 1);
}

function _lbResetView() {
  _lb.scale = 1; _lb.tx = 0; _lb.ty = 0;
  _lbApplyTransform();
}

// Zoom to `next` keeping the image point under (mx, my) fixed. With a
// center transform-origin, screen = c + t + s*q, so t' = m - c - (s'/s)(m - c - t).
// Omitting (mx, my) zooms about the stage center.
function _lbZoomTo(next, mx, my) {
  const s = _lb.scale;
  const s2 = Math.min(_LB_MAX, Math.max(_LB_MIN, next));
  const r = _lb.img.parentElement.getBoundingClientRect();
  const cx = r.left + r.width / 2, cy = r.top + r.height / 2;
  const dx = (mx == null ? cx : mx) - cx, dy = (my == null ? cy : my) - cy;
  _lb.tx = dx - (s2 / s) * (dx - _lb.tx);
  _lb.ty = dy - (s2 / s) * (dy - _lb.ty);
  _lb.scale = s2;
  if (s2 === 1) { _lb.tx = 0; _lb.ty = 0; }
  _lbApplyTransform();
}

function _lbShow(index) {
  const n = _lb.images.length;
  if (n === 0) return;
  _lb.index = ((index % n) + n) % n;
  const src = _lb.images[_lb.index];
  const name = _lbFileName(src.getAttribute('src'));
  _lb.img.src = src.getAttribute('src');
  _lb.img.alt = src.getAttribute('alt') || name;
  _lb.img.classList.toggle('img-invert', src.classList.contains('img-invert'));
  _lb.title.textContent = name;
  _lb.counter.textContent = n > 1 ? _lbT('lightbox.counter', { index: _lb.index + 1, total: n }) : '';
  _lb.el.classList.toggle('single', n < 2);
  _lbResetView();
}

// Images eligible for the lightbox inside a reading view. Linked images are
// excluded: a click on `<a><img></a>` must follow the link.
function _lbCollect(container) {
  return Array.from(container.querySelectorAll('img'))
    .filter(i => i.getAttribute('src') && !i.closest('a'));
}

function openImageLightbox(img) {
  if (!img) return;
  const container = img.closest('.reading-view-body, .cm-content') || img.parentElement;
  _lbBuild();
  _lbApplyLabels();
  _lb.images = _lbCollect(container);
  if (!_lb.images.includes(img)) _lb.images = [img];
  // A mouse click on a non-focusable <img> leaves focus on <body>; return
  // focus to the image itself then (tabindex=-1 makes it programmatically
  // focusable without adding it to the Tab order).
  const active = document.activeElement;
  if (active && active !== document.body) {
    _lb.restoreFocus = active;
  } else {
    if (!img.hasAttribute('tabindex')) img.setAttribute('tabindex', '-1');
    _lb.restoreFocus = img;
  }
  _lb.el.classList.remove('hidden');
  _lbShow(_lb.images.indexOf(img));
  _lb.onKey = _lbOnKey;
  // Capture phase: lightbox keys must win over global hotkeys and the editor.
  document.addEventListener('keydown', _lb.onKey, true);
  _lb.el.querySelector('.image-lightbox-close').focus();
}

function closeImageLightbox() {
  if (!_lb.el || _lb.el.classList.contains('hidden')) return;
  _lb.el.classList.add('hidden');
  _lb.el.classList.remove('is-panning');
  document.removeEventListener('keydown', _lb.onKey, true);
  _lb.onKey = null;
  _lb.images = [];
  _lb.drag = null;
  const back = _lb.restoreFocus;
  _lb.restoreFocus = null;
  if (back && back.isConnected && typeof back.focus === 'function') back.focus();
}

function _lbIsOpen() {
  return !!(_lb.el && !_lb.el.classList.contains('hidden'));
}

function _lbOnKey(e) {
  if (!_lbIsOpen()) return;
  let handled = true;
  switch (e.key) {
    case 'Escape': closeImageLightbox(); break;
    case 'ArrowLeft': _lbShow(_lb.index - 1); break;
    case 'ArrowRight': _lbShow(_lb.index + 1); break;
    case '+': case '=': _lbZoomTo(_lb.scale * _LB_STEP); break;
    case '-': case '_': _lbZoomTo(_lb.scale / _LB_STEP); break;
    case '0': _lbResetView(); break;
    case 'Tab': _lbTrapTab(e); break;
    default: handled = false;
  }
  if (handled && e.key !== 'Tab') e.preventDefault();
  // Modal: no key reaches app hotkeys / the editor underneath (Cmd+W must not
  // close the tab behind the viewer). Unhandled keys keep browser defaults.
  e.stopPropagation();
}

// Focus trap: cycle Tab / Shift+Tab within the overlay's visible buttons.
function _lbTrapTab(e) {
  const items = Array.from(_lb.el.querySelectorAll('button'))
    .filter(b => b.offsetParent !== null);
  if (items.length === 0) { e.preventDefault(); return; }
  const i = items.indexOf(document.activeElement);
  const next = e.shiftKey ? (i <= 0 ? items.length - 1 : i - 1) : (i === items.length - 1 ? 0 : i + 1);
  e.preventDefault();
  items[next].focus();
}

function _lbOnClick(e) {
  const btn = e.target.closest('[data-lb-action]');
  if (btn) {
    const a = btn.dataset.lbAction;
    if (a === 'close') closeImageLightbox();
    else if (a === 'prev') _lbShow(_lb.index - 1);
    else if (a === 'next') _lbShow(_lb.index + 1);
    else if (a === 'zoom-in') _lbZoomTo(_lb.scale * _LB_STEP);
    else if (a === 'zoom-out') _lbZoomTo(_lb.scale / _LB_STEP);
    else if (a === 'reset') _lbResetView();
    return;
  }
  // Backdrop click closes; a click on the image (or the end of a pan) doesn't.
  if (e.target === _lb.img || _lb.suppressClick) { _lb.suppressClick = false; return; }
  closeImageLightbox();
}

// Wheel zooms about the cursor. Trackpad pinch arrives as wheel+ctrlKey with
// small deltas, so it gets a steeper factor to feel 1:1.
function _lbOnWheel(e) {
  e.preventDefault();
  const k = e.ctrlKey ? 0.01 : 0.0015;
  _lbZoomTo(_lb.scale * Math.exp(-e.deltaY * k), e.clientX, e.clientY);
}

function _lbOnPointerDown(e) {
  if (e.button !== 0 || e.target !== _lb.img) return;
  _lb.suppressClick = false;
  _lb.drag = { x: e.clientX, y: e.clientY, tx: _lb.tx, ty: _lb.ty, moved: false, id: e.pointerId };
}

function _lbOnPointerMove(e) {
  const d = _lb.drag;
  if (!d) return;
  const dx = e.clientX - d.x, dy = e.clientY - d.y;
  if (!d.moved && Math.hypot(dx, dy) < 3) return;
  if (!d.moved) {
    // Capture only once a real drag starts: capturing on pointerdown would
    // retarget a plain click on the image to the stage (= backdrop close).
    d.moved = true;
    _lb.el.classList.add('is-panning');
    const stage = _lb.img.parentElement;
    if (stage.setPointerCapture) { try { stage.setPointerCapture(d.id); } catch (_e) { /* pointer gone */ } }
  }
  _lb.tx = d.tx + dx; _lb.ty = d.ty + dy;
  _lbApplyTransform();
}

function _lbOnPointerUp() {
  // A drag that ends over the backdrop must not read as a backdrop click.
  if (_lb.drag && _lb.drag.moved) _lb.suppressClick = true;
  if (_lb.el) _lb.el.classList.remove('is-panning');
  _lb.drag = null;
}

// Delegated opener: plain left-click on a reading-view image. Hover previews
// (.page-preview) are transient popovers, so they're left alone.
document.addEventListener('click', e => {
  if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const img = e.target && e.target.closest && e.target.closest('.reading-view-body img, .cm-lp-image-embed img');
  if (!img || img.closest('a') || img.closest('.page-preview') || !img.getAttribute('src')) return;
  e.preventDefault();
  openImageLightbox(img);
});
