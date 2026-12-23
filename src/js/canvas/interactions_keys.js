/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/interactions_keys.js
   Canvas-scoped keyboard shortcuts (undo/redo, delete,
   duplicate, select-all, nudge, space-pan, enter-to-edit).
   ═══════════════════════════════════════════════════════ */

'use strict';

function _canvasIsEditableFocus() {
  const el = document.activeElement;
  if (!el) return false;
  const tag = el.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || el.isContentEditable;
}

// The canvas listens on `window`, so keys meant for a text field, a dialog or
// a menu in front of it arrive here too. aria-modal covers the dialogs that do
// not use the shared overlay classes (publish, image lightbox).
function _canvasKeysBlocked() {
  return _canvasIsEditableFocus() || !!document.querySelector(
    '[aria-modal="true"]:not(.hidden), .modal-overlay:not(.hidden), .transfer-overlay:not(.hidden), #context-menu:not(.hidden), .modal-container.plugin-modal',
  );
}

// Text selected elsewhere in the window (a side panel, another pane) is what
// the user copies, not the selected card.
function _canvasTextSelectedOutside(wrapper) {
  const sel = typeof getSelection === 'function' ? getSelection() : null;
  return !!(sel && !sel.isCollapsed && sel.anchorNode && !wrapper.contains(sel.anchorNode));
}

// The focused button or link outside the canvas, if any: Space presses it.
function _canvasFocusedOutsideControl(wrapper) {
  const el = document.activeElement;
  return el && !wrapper.contains(el) && el.closest('button, a[href], select, summary, [role="button"]') ? el : null;
}

function _attachCanvasKeyboard(leafId, state, wrapper, redraw, signal) {
  // The canvas prevents the default of a press, so the focus stays where it
  // was: a note in the next pane would take the Backspace meant for a card, a
  // button the Space of a space-drag. Text selected before would also stay
  // what Cmd+C copies.
  wrapper.addEventListener('pointerdown', () => {
    const focused = document.activeElement;
    if (focused && focused !== document.body && !wrapper.contains(focused)) focused.blur();
    if (!_canvasIsEditableFocus() && _canvasTextSelectedOutside(wrapper)) getSelection().removeAllRanges();
  }, { signal });

  window.addEventListener('keydown', (ev) => {
    if (typeof _activeLeaf !== 'function' || _activeLeaf()?.id !== leafId) return;
    if (_canvasKeysBlocked()) return;
    if (ev.key === ' ') {
      if (_canvasFocusedOutsideControl(wrapper)) return;
      state._spaceDown = true;
      wrapper.classList.add('is-space-panning');
      ev.preventDefault();
      return;
    }

    const mod = ev.metaKey || ev.ctrlKey;
    const key = (ev.key || '').toLowerCase();
    if (mod && key === 'z') {
      ev.preventDefault();
      if (ev.shiftKey) { if (typeof _canvasRedo === 'function') _canvasRedo(leafId); }
      else if (typeof _canvasUndo === 'function') _canvasUndo(leafId);
      return;
    }
    if (mod && key === 'a') {
      ev.preventDefault();
      const all = (state.model && state.model.nodes) || [];
      state._selection = all.length ? new Set(all) : null;
      state._selectedEdgeId = null;
      redraw(state);
      return;
    }
    if (mod && key === 'd' && !state.readonly) {
      ev.preventDefault();
      if (typeof _canvasDuplicateSelection === 'function') _canvasDuplicateSelection(leafId, state);
      return;
    }
    if (mod && (key === 'c' || key === 'x') && _canvasTextSelectedOutside(wrapper)) return;
    if (mod && key === 'c') {
      if (typeof _canvasCopySelection === 'function' && _canvasCopySelection(state)) ev.preventDefault();
      return;
    }
    if (mod && key === 'x' && !state.readonly) {
      if (typeof _canvasCutSelection === 'function' && _canvasCutSelection(leafId, state)) ev.preventDefault();
      return;
    }
    if (ev.shiftKey && !mod && (ev.key === '!' || ev.code === 'Digit1')) {
      ev.preventDefault();
      const bounds = _Camera.computeNodeBounds(state.model.nodes);
      if (bounds) _Camera.animateTo(state, bounds, 48, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
      return;
    }
    if (ev.shiftKey && !mod && (ev.key === '@' || ev.code === 'Digit2')) {
      ev.preventDefault();
      const sel = state._selection && state._selection.size ? Array.from(state._selection) : null;
      const bounds = sel ? _Camera.computeNodeBounds(sel) : null;
      if (bounds) _Camera.animateTo(state, bounds, 64, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
      return;
    }
    if ((ev.key === 'Delete' || ev.key === 'Backspace') && !state.readonly) {
      if ((state._selection && state._selection.size) || state._selectedEdgeId) {
        ev.preventDefault();
        if (typeof _canvasDeleteSelection === 'function') _canvasDeleteSelection(leafId, state);
      }
      return;
    }
    if (ev.key === 'Escape') {
      if (typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(state);
      state.editingNodeId = null;
      state.editingEdgeId = null;
      state._selection = null;
      state._selectedEdgeId = null;
      redraw(state);
      return;
    }
    if ((ev.key === 'Enter' || ev.key === 'F2') && !state.readonly && state._selection && state._selection.size === 1) {
      const only = Array.from(state._selection)[0];
      if (only.type === 'text') {
        ev.preventDefault();
        state.editingNodeId = only.id;
        redraw(state);
      }
      return;
    }
    if (['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(ev.key) && !state.readonly && state._selection && state._selection.size) {
      ev.preventDefault();
      const step = ev.shiftKey ? 20 : 5;
      const ndx = ev.key === 'ArrowLeft' ? -step : (ev.key === 'ArrowRight' ? step : 0);
      const ndy = ev.key === 'ArrowUp' ? -step : (ev.key === 'ArrowDown' ? step : 0);
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      for (const n of state._selection) { n.x += ndx; n.y += ndy; }
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      redraw(state);
    }
  }, { signal });

  window.addEventListener('keyup', (ev) => {
    if (ev.key === ' ') {
      state._spaceDown = false;
      wrapper.classList.remove('is-space-panning');
    }
  }, { signal });
}

function _attachCanvasWheelAndTouch(state, wrapper, redraw, signal) {
  wrapper.addEventListener('wheel', (ev) => {
    const content = ev.target && ev.target.closest && ev.target.closest('.canvas-node.is-focused .canvas-node-content');
    if (content && !(ev.ctrlKey || ev.metaKey)) {
      if (content.scrollHeight > content.clientHeight + 1 || content.scrollWidth > content.clientWidth + 1) return;
    }
    ev.preventDefault();
    const mult = ev.deltaMode === 1 ? 40 : (ev.deltaMode === 2 ? 800 : 1);
    const dx = (ev.deltaX || 0) * mult;
    const dy = (ev.deltaY || 0) * mult;
    const isZoom = ev.ctrlKey || ev.metaKey || state._spaceDown || (state.wheelBehavior !== 'pan' && dx === 0 && !ev.shiftKey);
    if (isZoom) {
      _Camera.applyWheelZoom(state.view, wrapper, ev, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
    } else {
      state.view.offsetX -= (ev.shiftKey && dx === 0) ? dy : dx;
      state.view.offsetY -= (ev.shiftKey && dx === 0) ? 0 : dy;
    }
    if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { viewport: true, menu: true });
    else redraw(state);
  }, { signal, passive: false });

  let touchState = null;
  wrapper.addEventListener('touchstart', (ev) => {
    if (ev.touches.length === 1) {
      const t = ev.touches[0];
      touchState = { kind: 'pan', x: t.clientX, y: t.clientY, ox: state.view.offsetX, oy: state.view.offsetY };
    } else if (ev.touches.length === 2) {
      const [a, b] = [ev.touches[0], ev.touches[1]];
      const dist = Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY) || 1;
      touchState = {
        kind: 'pinch',
        cx: (a.clientX + b.clientX) / 2,
        cy: (a.clientY + b.clientY) / 2,
        dist,
        scale: state.view.scale || 1,
        ox: state.view.offsetX,
        oy: state.view.offsetY,
      };
    }
  }, { signal, passive: true });

  wrapper.addEventListener('touchmove', (ev) => {
    if (!touchState) return;
    if (touchState.kind === 'pan' && ev.touches.length === 1) {
      const t = ev.touches[0];
      state.view.offsetX = touchState.ox + (t.clientX - touchState.x);
      state.view.offsetY = touchState.oy + (t.clientY - touchState.y);
      ev.preventDefault();
      if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { viewport: true, menu: true });
    } else if (touchState.kind === 'pinch' && ev.touches.length === 2) {
      const [a, b] = [ev.touches[0], ev.touches[1]];
      const dist = Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY) || 1;
      const factor = dist / touchState.dist;
      const rect = wrapper.getBoundingClientRect();
      const px = touchState.cx - rect.left;
      const py = touchState.cy - rect.top;
      const nextScale = Math.max(CANVAS_CONFIG.minScale, Math.min(CANVAS_CONFIG.maxScale, touchState.scale * factor));
      const ratio = nextScale / touchState.scale;
      state.view.offsetX = px - (px - touchState.ox) * ratio;
      state.view.offsetY = py - (py - touchState.oy) * ratio;
      state.view.scale = nextScale;
      ev.preventDefault();
      if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { viewport: true, menu: true });
    }
  }, { signal, passive: false });

  wrapper.addEventListener('touchend', () => { touchState = null; }, { signal });
  wrapper.addEventListener('touchcancel', () => { touchState = null; }, { signal });
  window.addEventListener('blur', () => { touchState = null; }, { signal });
}

function _canvasOpenSafeUrl(safeUrl) {
  if (!safeUrl) return;
  if (typeof isWebViewerEnabled === 'function' && isWebViewerEnabled() && typeof openUrlInWebViewer === 'function') {
    openUrlInWebViewer(safeUrl, { newTab: true });
    return;
  }
  const a = document.createElement('a');
  a.href = safeUrl;
  a.target = '_blank';
  a.rel = 'noopener noreferrer';
  a.click();
}

function _attachCanvasDblClickAndHover(leafId, state, wrapper, redraw, helpers, signal) {
  wrapper.addEventListener('dblclick', (ev) => {
    if (ev.target && ev.target.closest && ev.target.closest('.canvas-controls, .canvas-card-menu, .canvas-menu-container')) return;
    const resizer = ev.target && ev.target.closest && ev.target.closest('.canvas-node-resizer');
    if (resizer && !state.readonly) {
      const node = helpers.interactionTargetNode(resizer);
      const nodeEl = node && state._nodeEls ? state._nodeEls.get(node.id) : null;
      const contentEl = nodeEl ? nodeEl.querySelector('.canvas-node-content') : null;
      if (node && contentEl) {
        if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
        if (resizer.dataset.resize === 'bottom') node.height = Math.max(60, Math.min(2000, Math.ceil(contentEl.scrollHeight + 8)));
        else if (resizer.dataset.resize === 'right') node.width = Math.max(120, Math.min(2000, Math.ceil(contentEl.scrollWidth + 8)));
        if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
        redraw(state);
      }
      return;
    }

    const edgeEl = ev.target && ev.target.closest && ev.target.closest('.canvas-edges g[data-edge-id], .canvas-path-label-wrapper');
    if (edgeEl && !state.readonly) {
      state._selectedEdgeId = edgeEl.dataset.edgeId;
      state.editingEdgeId = edgeEl.dataset.edgeId;
      redraw(state);
      return;
    }

    const node = helpers.hitNode(ev);
    if (node) {
      if (node.type === 'text' && !state.readonly) {
        state._selection = new Set([node]);
        state.editingNodeId = node.id;
        redraw(state);
      } else if (node.type === 'file' && node.file && typeof openFileInEditor === 'function') {
        openFileInEditor(_canvasBasename(node.file), node.file);
      } else if (node.type === 'link' && node.url) {
        _canvasOpenSafeUrl(typeof _canvasSafeHttpUrl === 'function' ? _canvasSafeHttpUrl(node.url) : null);
      }
      return;
    }

    if (state.readonly) return;
    const world = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
    const d = CANVAS_CONFIG.defaultTextNode;
    const newNode = {
      id: 'n' + Date.now().toString(36) + Math.random().toString(36).slice(2, 5),
      type: 'text', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2),
      width: d.width, height: d.height, text: '', color: null, _zIndex: ++state._zCounter,
    };
    if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
    state.model.nodes.push(newNode);
    state._selection = new Set([newNode]);
    state.editingNodeId = newNode.id;
    if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
    redraw(state);
  }, { signal });

  wrapper.addEventListener('mouseover', (ev) => {
    if (helpers.isDragging() || state.readonly) return;
    const nodeEl = ev.target && ev.target.closest && ev.target.closest('.canvas-node');
    const nextId = nodeEl && wrapper.contains(nodeEl) ? nodeEl.dataset.nodeId : null;
    if (nextId !== state._hoverNodeId) {
      state._hoverNodeId = nextId;
      if (typeof _syncCanvasInteractionLayer === 'function') _syncCanvasInteractionLayer(state);
    }
  }, { signal });

  wrapper.addEventListener('mouseleave', () => {
    if (state._hoverNodeId) {
      state._hoverNodeId = null;
      if (typeof _syncCanvasInteractionLayer === 'function') _syncCanvasInteractionLayer(state);
    }
  }, { signal });
}
