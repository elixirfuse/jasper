/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/menu.js
   Canvas viewport controls, bottom card dock, and floating
   selection/edge context action menu.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CANVAS_ICONS = {
  lock: '<svg viewBox="0 0 24 24"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>',
  unlock: '<svg viewBox="0 0 24 24"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/></svg>',
  grid: '<svg viewBox="0 0 24 24"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>',
  plus: '<svg viewBox="0 0 24 24"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>',
  minus: '<svg viewBox="0 0 24 24"><line x1="5" y1="12" x2="19" y2="12"/></svg>',
  reset: '<svg viewBox="0 0 24 24"><polyline points="1 4 1 10 7 10"/><path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10"/></svg>',
  fit: '<svg viewBox="0 0 24 24"><polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/></svg>',
  undo: '<svg viewBox="0 0 24 24"><polyline points="9 14 4 9 9 4"/><path d="M20 20v-7a4 4 0 0 0-4-4H4"/></svg>',
  redo: '<svg viewBox="0 0 24 24"><polyline points="15 14 20 9 15 4"/><path d="M4 20v-7a4 4 0 0 1 4-4h12"/></svg>',
  card: '<svg viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="2"/><line x1="7" y1="9" x2="17" y2="9"/><line x1="7" y1="13" x2="13" y2="13"/></svg>',
  note: '<svg viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>',
  media: '<svg viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>',
  link: '<svg viewBox="0 0 24 24"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>',
  group: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="16" rx="2" stroke-dasharray="3 2"/><line x1="6" y1="2" x2="12" y2="2"/></svg>',
  palette: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><circle cx="9" cy="10" r="1"/><circle cx="15" cy="10" r="1"/><circle cx="12" cy="15" r="1"/></svg>',
  edit: '<svg viewBox="0 0 24 24"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/></svg>',
  trash: '<svg viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14H6L5 6"/><path d="M10 11v6"/><path d="M14 11v6"/></svg>',
  dup: '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
  swap: '<svg viewBox="0 0 24 24"><polyline points="17 1 21 5 17 9"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><polyline points="7 23 3 19 7 15"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/></svg>',
  open: '<svg viewBox="0 0 24 24"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg>',
  align: '<svg viewBox="0 0 24 24"><line x1="4" y1="4" x2="4" y2="20"/><rect x="8" y="6" width="10" height="4" rx="1"/><rect x="8" y="14" width="6" height="4" rx="1"/></svg>',
  arrowStart: '<svg viewBox="0 0 24 24"><polyline points="9 18 3 12 9 6"/><line x1="3" y1="12" x2="21" y2="12"/></svg>',
  arrowEnd: '<svg viewBox="0 0 24 24"><polyline points="15 6 21 12 15 18"/><line x1="3" y1="12" x2="21" y2="12"/></svg>',
  image: '<svg viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="M21 15l-5-5L5 21"/></svg>',
  bgStyle: '<svg viewBox="0 0 24 24"><rect x="3" y="3" width="8" height="8"/><rect x="13" y="3" width="8" height="8"/><rect x="3" y="13" width="8" height="8"/><rect x="13" y="13" width="8" height="8"/></svg>',
  clear: '<svg viewBox="0 0 24 24"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>',
};

function _ct(key, fallback) {
  if (typeof I18n !== 'undefined' && I18n && typeof I18n.t === 'function') {
    const v = I18n.t(key);
    if (v && v !== key) return v;
  }
  return fallback;
}

function _makeCanvasBtn(iconKey, label, onClick, cls) {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = cls || 'canvas-control-item';
  btn.title = label;
  btn.setAttribute('aria-label', label);
  btn.innerHTML = _CANVAS_ICONS[iconKey] || '';
  btn.addEventListener('pointerdown', e => e.stopPropagation());
  btn.addEventListener('mousedown', e => e.stopPropagation());
  btn.addEventListener('click', (e) => { e.stopPropagation(); onClick(e, btn); });
  return btn;
}

function _buildCanvasChrome(leafId, state) {
  const wrapper = state.wrapperEl;
  if (!wrapper) return;

  const controls = document.createElement('div');
  controls.className = 'canvas-controls';

  const gMode = document.createElement('div');
  gMode.className = 'canvas-control-group';
  const lockBtn = _makeCanvasBtn('unlock', _ct('canvas.readonly', 'Read-only'), () => {
    state.readonly = !state.readonly;
    if (state.readonly) state.editingNodeId = null;
    drawCanvasScene(state);
  });
  const gridBtn = _makeCanvasBtn('grid', _ct('canvas.snap_grid', 'Snap to grid'), () => {
    state.snapToGrid = !state.snapToGrid;
    _updateCanvasControlsUI(state);
  });
  gMode.appendChild(lockBtn);
  gMode.appendChild(gridBtn);

  const gZoom = document.createElement('div');
  gZoom.className = 'canvas-control-group';
  gZoom.appendChild(_makeCanvasBtn('plus', _ct('canvas.zoom_in', 'Zoom in'), () => _canvasZoomStep(state, 1.25)));
  gZoom.appendChild(_makeCanvasBtn('reset', _ct('canvas.zoom_reset', 'Reset zoom'), () => {
    _canvasZoomStep(state, 1 / (state.view.scale || 1));
  }));
  gZoom.appendChild(_makeCanvasBtn('fit', _ct('canvas.zoom_fit', 'Zoom to fit'), () => {
    const bounds = _Camera.computeNodeBounds(state.model.nodes);
    if (bounds) {
      _Camera.zoomToFit(state.view, wrapper, bounds, 48, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
      drawCanvasScene(state);
    }
  }));
  const groupsBtn = _makeCanvasBtn('group', _ct('canvas.jump_group', 'Jump to group'), (_e, btn) => {
    if (typeof _openCanvasGroupJumpMenu === 'function') _openCanvasGroupJumpMenu(state, btn);
  });
  gZoom.appendChild(groupsBtn);
  gZoom.appendChild(_makeCanvasBtn('minus', _ct('canvas.zoom_out', 'Zoom out'), () => _canvasZoomStep(state, 0.8)));

  const gHist = document.createElement('div');
  gHist.className = 'canvas-control-group';
  const undoBtn = _makeCanvasBtn('undo', _ct('canvas.undo', 'Undo'), () => { if (typeof _canvasUndo === 'function') _canvasUndo(leafId); });
  const redoBtn = _makeCanvasBtn('redo', _ct('canvas.redo', 'Redo'), () => { if (typeof _canvasRedo === 'function') _canvasRedo(leafId); });
  gHist.appendChild(undoBtn);
  gHist.appendChild(redoBtn);

  controls.appendChild(gMode);
  controls.appendChild(gZoom);
  controls.appendChild(gHist);
  wrapper.appendChild(controls);

  const dock = document.createElement('div');
  dock.className = 'canvas-card-menu';
  const dockSpec = [
    ['card', 'card', _ct('canvas.add_blank_card', 'Blank card'), () => canvasAddBlankCard(leafId)],
    ['note', 'note', _ct('canvas.add_from_note', 'From note'), () => canvasAddFromNote(leafId)],
    ['media', 'media', _ct('canvas.add_media', 'Media'), () => canvasAddMedia(leafId)],
    ['link', 'link', _ct('canvas.add_link', 'Add web link'), () => canvasAddLink(leafId)],
    ['group', 'group', _ct('canvas.add_group', 'Add group'), () => canvasAddGroup(leafId)],
  ];
  for (const [tool, icon, label, fn] of dockSpec) {
    const b = _makeCanvasBtn(icon, label, fn, 'canvas-card-menu-button');
    b.draggable = true;
    b.addEventListener('dragstart', e => {
      if (e.dataTransfer) { e.dataTransfer.setData('application/x-jasper-canvas-tool', tool); e.dataTransfer.effectAllowed = 'copy'; }
    });
    dock.appendChild(b);
  }
  wrapper.appendChild(dock);

  state._ctrlEls = { lockBtn, gridBtn, groupsBtn, undoBtn, redoBtn, dock };
  _updateCanvasControlsUI(state);
}

function _canvasZoomStep(state, factor) {
  const wrapper = state.wrapperEl;
  if (!wrapper) return;
  const cx = (wrapper.clientWidth || 800) / 2;
  const cy = (wrapper.clientHeight || 600) / 2;
  const oldS = state.view.scale || 1;
  const newS = Math.max(CANVAS_CONFIG.minScale, Math.min(CANVAS_CONFIG.maxScale, oldS * factor));
  state.view.offsetX = cx - (cx - state.view.offsetX) * (newS / oldS);
  state.view.offsetY = cy - (cy - state.view.offsetY) * (newS / oldS);
  state.view.scale = newS;
  drawCanvasScene(state);
}

function _updateCanvasControlsUI(state) {
  const els = state && state._ctrlEls;
  if (!els) return;
  els.lockBtn.innerHTML = state.readonly ? _CANVAS_ICONS.lock : _CANVAS_ICONS.unlock;
  els.lockBtn.classList.toggle('is-active', !!state.readonly);
  els.gridBtn.classList.toggle('is-active', !!state.snapToGrid);
  els.undoBtn.classList.toggle('is-disabled', !(state._undoStack && state._undoStack.length > 0) || !!state.readonly);
  els.redoBtn.classList.toggle('is-disabled', !(state._redoStack && state._redoStack.length > 0) || !!state.readonly);
  els.dock.classList.toggle('hidden', !!state.readonly);
  if (els.groupsBtn) {
    const hasGroups = !!((state.model && state.model.nodes) || []).some(n => n.type === 'group');
    els.groupsBtn.classList.toggle('hidden', !hasGroups);
  }
}

function _openCanvasColorSubmenu(state, menuEl, targets) {
  const existing = menuEl.querySelector('.canvas-submenu');
  if (existing) { existing.remove(); return; }
  const sub = document.createElement('div');
  sub.className = 'canvas-submenu';

  const applyColor = (c) => {
    if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
    for (const item of targets) item.color = c || null;
    if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(state.leafId);
    drawCanvasScene(state);
  };

  const resetBtn = document.createElement('button');
  resetBtn.type = 'button';
  resetBtn.className = 'canvas-color-picker-item is-reset';
  resetBtn.title = _ct('canvas.color_default', 'Default');
  resetBtn.setAttribute('aria-label', resetBtn.title);
  resetBtn.addEventListener('click', (e) => { e.stopPropagation(); applyColor(null); });
  sub.appendChild(resetBtn);

  const colorNames = { '1': 'Red', '2': 'Orange', '3': 'Yellow', '4': 'Green', '5': 'Cyan', '6': 'Purple' };
  for (const idx of ['1', '2', '3', '4', '5', '6']) {
    const sw = document.createElement('button');
    sw.type = 'button';
    sw.className = `canvas-color-picker-item mod-canvas-color-${idx}`;
    const cLabel = _ct(`canvas.color_${idx}`, colorNames[idx]);
    sw.title = cLabel;
    sw.setAttribute('aria-label', cLabel);
    sw.style.setProperty('--canvas-color', CANVAS_COLOR_PRESETS[idx]);
    sw.addEventListener('click', (e) => { e.stopPropagation(); applyColor(idx); });
    sub.appendChild(sw);
  }

  const customWrap = document.createElement('label');
  customWrap.className = 'canvas-color-picker-item canvas-color-picker-custom';
  const customLabel = _ct('canvas.color_custom', 'Custom color');
  customWrap.title = customLabel;
  const input = document.createElement('input');
  input.type = 'color';
  input.value = '#c04a27';
  input.setAttribute('aria-label', customLabel);
  input.addEventListener('change', (e) => { e.stopPropagation(); applyColor(input.value); });
  customWrap.appendChild(input);
  sub.appendChild(customWrap);
  menuEl.appendChild(sub);
}

// Puts the selection toolbar back in place of a prompt that is done. Not on
// every redraw: a prompt that refused its input stays open for a correction.
function _canvasClosePrompt(state) {
  state._lastMenuKey = '';
  drawCanvasScene(state);
}

function _openCanvasInlinePrompt(state, placeholder, initialValue, onCommit) {
  const host = state.menuContainerEl;
  if (!host) return;
  host.classList.remove('hidden');
  host.textContent = '';
  const form = document.createElement('form');
  form.className = 'canvas-menu canvas-inline-prompt';
  const inp = document.createElement('input');
  inp.type = 'text';
  inp.className = 'canvas-inline-input';
  inp.placeholder = placeholder;
  inp.value = initialValue || '';
  inp.addEventListener('pointerdown', e => e.stopPropagation());
  inp.addEventListener('keydown', e => {
    e.stopPropagation();
    if (e.key === 'Escape') { e.preventDefault(); _canvasClosePrompt(state); }
  });
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    e.stopPropagation();
    onCommit(inp.value);
  });
  form.appendChild(inp);
  host.appendChild(form);
  setTimeout(() => { if (inp.isConnected) { inp.focus(); inp.select(); } }, 0);
}

function _syncCanvasSelectionMenu(leafId, state) {
  const host = state.menuContainerEl;
  if (!host) return;
  if (state.readonly || state.editingNodeId || state.editingEdgeId || state._isDragging) {
    state._lastMenuKey = '';
    host.classList.add('hidden');
    host.textContent = '';
    return;
  }

  const sel = state._selection ? Array.from(state._selection) : [];
  const edge = !sel.length && state._selectedEdgeId
    ? (state.model.edges || []).find(e => e.id === state._selectedEdgeId)
    : null;

  if (!sel.length && !edge) {
    state._lastMenuKey = '';
    host.classList.add('hidden');
    host.textContent = '';
    return;
  }

  let anchorWorld = null;
  if (sel.length) {
    const b = _Camera.computeNodeBounds(sel);
    if (b) anchorWorld = { x: (b.minX + b.maxX) / 2, y: b.minY };
  } else if (edge) {
    const from = state.model.nodes.find(n => n.id === edge.fromNode);
    const to = state.model.nodes.find(n => n.id === edge.toNode);
    if (from && to) anchorWorld = _canvasEdgeBezier(from, to, edge).midpoint;
  }
  if (!anchorWorld) { host.classList.add('hidden'); return; }

  const scale = state.view.scale || 1;
  const sx = anchorWorld.x * scale + (state.view.offsetX || 0);
  const sy = anchorWorld.y * scale + (state.view.offsetY || 0) - 12;
  const w = (state.wrapperEl && state.wrapperEl.clientWidth) || 800;
  host.style.left = `${Math.max(120, Math.min(w - 120, sx))}px`;
  host.style.top = `${Math.max(48, sy)}px`;
  host.classList.remove('hidden');

  const menuKey = sel.length
    ? `n:${sel.map(n => `${n.id}:${n.type}:${n.background || ''}:${n.backgroundStyle || ''}`).join(',')}`
    : `e:${edge.id}`;
  if (state._lastMenuKey === menuKey && host.firstElementChild) return;
  state._lastMenuKey = menuKey;
  host.textContent = '';

  const menu = document.createElement('div');
  menu.className = 'canvas-menu';
  menu.addEventListener('pointerdown', e => e.stopPropagation());
  menu.addEventListener('mousedown', e => e.stopPropagation());

  if (edge) {
    menu.appendChild(_makeCanvasBtn('palette', _ct('canvas.color', 'Color'), () => _openCanvasColorSubmenu(state, menu, [edge])));
    menu.appendChild(_makeCanvasBtn('edit', _ct('canvas.edit_label', 'Edit label'), () => { state.editingEdgeId = edge.id; drawCanvasScene(state); }));
    menu.appendChild(_makeCanvasBtn('arrowStart', _ct('canvas.toggle_from_arrow', 'Toggle start arrow'), () => {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      edge.fromEnd = edge.fromEnd === 'arrow' ? 'none' : 'arrow';
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      drawCanvasScene(state);
    }));
    menu.appendChild(_makeCanvasBtn('arrowEnd', _ct('canvas.toggle_to_arrow', 'Toggle end arrow'), () => {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      edge.toEnd = edge.toEnd === 'arrow' ? 'none' : 'arrow';
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      drawCanvasScene(state);
    }));
    menu.appendChild(_makeCanvasBtn('swap', _ct('canvas.swap_direction', 'Swap direction'), () => {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      [edge.fromNode, edge.toNode] = [edge.toNode, edge.fromNode];
      [edge.fromSide, edge.toSide] = [edge.toSide, edge.fromSide];
      [edge.fromEnd, edge.toEnd] = [edge.toEnd, edge.fromEnd];
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      drawCanvasScene(state);
    }));
    menu.appendChild(_makeCanvasBtn('trash', _ct('canvas.delete', 'Delete'), () => _canvasDeleteSelection(leafId, state)));
    host.appendChild(menu);
    return;
  }

  menu.appendChild(_makeCanvasBtn('palette', _ct('canvas.color', 'Color'), () => _openCanvasColorSubmenu(state, menu, sel)));
  if (sel.length === 1) {
    const n = sel[0];
    if (n.type === 'text') {
      menu.appendChild(_makeCanvasBtn('edit', _ct('canvas.edit', 'Edit'), () => { state.editingNodeId = n.id; drawCanvasScene(state); }));
      menu.appendChild(_makeCanvasBtn('note', _ct('canvas.convert_to_file', 'Convert to note'), () => _canvasConvertTextToFile(leafId, state, n)));
    } else if (n.type === 'file') {
      menu.appendChild(_makeCanvasBtn('open', _ct('canvas.open_file', 'Open file'), () => {
        if (typeof openFileInEditor === 'function' && n.file) openFileInEditor(_canvasBasename(n.file), n.file);
      }));
      menu.appendChild(_makeCanvasBtn('edit', _ct('canvas.edit_subpath', 'Edit subpath'), () => {
        if (typeof _openCanvasSubpathPicker === 'function') _openCanvasSubpathPicker(leafId, state, n);
      }));
      menu.appendChild(_makeCanvasBtn('swap', _ct('canvas.swap_file', 'Swap file'), () => {
        if (typeof _canvasSwapNodeFile === 'function') _canvasSwapNodeFile(leafId, state, n);
      }));
    } else if (n.type === 'link') {
      menu.appendChild(_makeCanvasBtn('edit', _ct('canvas.edit_url', 'Edit URL'), () => {
        _openCanvasInlinePrompt(state, 'https://example.com', n.url || '', val => {
          const safe = typeof _canvasSafeHttpUrl === 'function' ? _canvasSafeHttpUrl(val) : null;
          if (!safe) {
            if (typeof showToast === 'function') showToast(_ct('canvas.invalid_url', 'Enter a valid http:// or https:// URL'));
            return;
          }
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          n.url = safe;
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          _canvasClosePrompt(state);
        });
      }));
    } else if (n.type === 'group') {
      menu.appendChild(_makeCanvasBtn('edit', _ct('canvas.edit_label', 'Edit label'), () => {
        _openCanvasInlinePrompt(state, _ct('canvas.group_label_placeholder', 'Group label'), n.label || '', val => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          n.label = val.trim();
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          _canvasClosePrompt(state);
        });
      }));
      menu.appendChild(_makeCanvasBtn('image', _ct('canvas.set_background', 'Set background image'), () => {
        if (typeof openQuickSwitcher !== 'function') return;
        openQuickSwitcher({
          filter: f => /\.(png|jpe?g|gif|svg|webp|bmp|avif)$/i.test(f.name),
          onPick: f => {
            if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
            n.background = f.rel_path;
            n.backgroundStyle = n.backgroundStyle || 'cover';
            if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
            drawCanvasScene(state);
          },
        });
      }));
      if (n.background) {
        menu.appendChild(_makeCanvasBtn('bgStyle', _ct('canvas.bg_style', `Background style: ${n.backgroundStyle || 'cover'}`), () => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          const order = ['cover', 'ratio', 'repeat'];
          const cur = order.indexOf(n.backgroundStyle || 'cover');
          n.backgroundStyle = order[(cur + 1) % order.length];
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          drawCanvasScene(state);
        }));
        menu.appendChild(_makeCanvasBtn('clear', _ct('canvas.clear_background', 'Clear background'), () => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          n.background = null;
          n.backgroundStyle = null;
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          drawCanvasScene(state);
        }));
      }
      menu.appendChild(_makeCanvasBtn('align', _ct('canvas.arrange', 'Arrange'), () => {
        if (typeof _openCanvasAlignSubmenu === 'function') _openCanvasAlignSubmenu(leafId, state, menu);
      }));
    }
  } else {
    menu.appendChild(_makeCanvasBtn('group', _ct('canvas.group_selection', 'Group selection'), () => canvasAddGroup(leafId)));
    menu.appendChild(_makeCanvasBtn('align', _ct('canvas.arrange', 'Arrange'), () => {
      if (typeof _openCanvasAlignSubmenu === 'function') _openCanvasAlignSubmenu(leafId, state, menu);
    }));
  }

  menu.appendChild(_makeCanvasBtn('fit', _ct('canvas.zoom_fit', 'Zoom to selection'), () => {
    const b = _Camera.computeNodeBounds(sel);
    if (b && state.wrapperEl) {
      _Camera.zoomToFit(state.view, state.wrapperEl, b, 48, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
      drawCanvasScene(state);
    }
  }));
  menu.appendChild(_makeCanvasBtn('dup', _ct('canvas.duplicate', 'Duplicate'), () => _canvasDuplicateSelection(leafId, state)));
  menu.appendChild(_makeCanvasBtn('trash', _ct('canvas.delete', 'Delete'), () => _canvasDeleteSelection(leafId, state)));
  host.appendChild(menu);
}
