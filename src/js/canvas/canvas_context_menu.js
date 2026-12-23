/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas_context_menu.js
   Right-click context menus (background/node/edge) &
   empty-space edge-drop creation menu.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _canvasDismissDropMenu() {
  const prev = document.querySelectorAll('.canvas-edge-drop-menu');
  for (const el of prev) el.remove();
}

function _canvasExtractWikiTargets(mdText) {
  const found = [];
  const seen = new Set();
  const re = /\[\[([^\]|#]+?)(?:#[^\]|]+?)?(?:\\?\|[^\]]+)?\]\]/g; // `\|` in a table
  let m;
  while ((m = re.exec(mdText || '')) !== null) {
    const name = m[1].trim();
    if (!name || seen.has(name.toLowerCase())) continue;
    seen.add(name.toLowerCase());
    found.push(name);
    if (found.length >= 8) break;
  }
  return found;
}

function _canvasCreateConnectedNode(leafId, state, drag, makeNode) {
  if (!state || state.readonly || !drag || !drag.fromNode) return null;
  if (typeof _canvasPushSnapshot === 'function' && drag.pre) _canvasPushSnapshot(state, drag.pre);
  else if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);

  const n = makeNode();
  n._zIndex = ++state._zCounter;
  state.model.nodes.push(n);

  const opposite = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' }[drag.fromSide] || 'left';
  state.model.edges.push({
    id: _canvasMakeId('e'),
    fromNode: drag.fromNode.id,
    fromSide: drag.fromSide,
    fromEnd: 'none',
    toNode: n.id,
    toSide: opposite,
    toEnd: 'arrow',
    color: null,
    label: null,
  });

  state._selection = new Set([n]);
  state._selectedEdgeId = null;
  if (n.type === 'text') state.editingNodeId = n.id;
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  drawCanvasScene(state);
  return n;
}

function _openCanvasEdgeDropMenu(leafId, state, drag, clientX, clientY) {
  if (!state || state.readonly || !drag || !drag.fromNode) return;
  _canvasDismissDropMenu();
  const world = _Camera.worldFromScreen(state.view, state.wrapperEl, clientX, clientY);
  const items = [];

  const placeAtDrop = (type, extra) => {
    const def = type === 'file' ? CANVAS_CONFIG.defaultFileNode : CANVAS_CONFIG.defaultTextNode;
    return _canvasCreateConnectedNode(leafId, state, drag, () => ({
      id: _canvasMakeId('n'),
      type,
      x: Math.round(world.x - def.width / 2),
      y: Math.round(world.y - def.height / 2),
      width: def.width,
      height: def.height,
      color: null,
      ...extra,
    }));
  };

  items.push({
    label: _ct('canvas.add_blank_card', 'Add card'),
    action: () => placeAtDrop('text', { text: '' }),
  });

  if (typeof openQuickSwitcher === 'function') {
    items.push({
      label: _ct('canvas.add_from_note', 'Add note from vault'),
      action: () => openQuickSwitcher({
        filter: f => f.name.toLowerCase().endsWith('.md'),
        onPick: f => placeAtDrop('file', { file: f.rel_path, subpath: null }),
      }),
    });
    items.push({
      label: _ct('canvas.add_media', 'Add media from vault'),
      action: () => openQuickSwitcher({
        filter: f => CANVAS_MEDIA_EXTENSIONS.some(ext => f.name.toLowerCase().endsWith(ext)),
        onPick: f => placeAtDrop('file', { file: f.rel_path, subpath: null }),
      }),
    });
  }

  if (typeof showContextMenu === 'function') {
    showContextMenu(clientX, clientY, items);
  }

  // Enrich with outgoing wikilinks from source note if available
  const srcNode = drag.fromNode;
  if (srcNode.type === 'file' && srcNode.file && window.__TAURI__ && typeof api !== 'undefined' && api.readFile) {
    const ownItem = document.getElementById('context-menu')?.firstElementChild;
    api.readFile(srcNode.file).then(raw => {
      if (typeof _canvasResolveVaultFile !== 'function') return;
      // [[Note]] has no extension, vault entries do. Keyed by path: two links
      // can name one file.
      const entries = new Map();
      for (const target of _canvasExtractWikiTargets(raw)) {
        const entry = _canvasResolveVaultFile(target) || _canvasResolveVaultFile(`${target}.md`);
        if (entry) entries.set(entry.rel_path, entry);
      }
      if (!entries.size) return;
      const ctxMenu = document.getElementById('context-menu');
      if (!ctxMenu || ctxMenu.classList.contains('hidden')) return;
      if (ctxMenu.firstElementChild !== ownItem) return; // another menu opened meanwhile
      const sep = document.createElement('div');
      sep.className = 'context-menu-separator';
      ctxMenu.appendChild(sep);
      for (const entry of entries.values()) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'context-menu-item';
        btn.textContent = entry.name.replace(/\.md$/i, '');
        btn.addEventListener('click', () => {
          if (typeof hideContextMenu === 'function') hideContextMenu();
          placeAtDrop('file', { file: entry.rel_path, subpath: null });
        });
        ctxMenu.appendChild(btn);
      }
      // showContextMenu placed the shorter menu: keep the longer one in the window.
      const rect = ctxMenu.getBoundingClientRect();
      const top = Math.max(8, window.innerHeight - rect.height - 8);
      if (rect.top > top) ctxMenu.style.top = `${top}px`;
    }).catch(() => {});
  }
}

function _openCanvasContextMenu(leafId, state, ev, hitNode, hitEdgeId) {
  if (!state || typeof showContextMenu !== 'function') return;
  const world = _Camera.worldFromScreen(state.view, state.wrapperEl, ev.clientX, ev.clientY);
  const items = [];

  if (hitEdgeId) {
    const edge = (state.model.edges || []).find(e => e.id === hitEdgeId);
    if (!edge) return;
    state._selection = null;
    state._selectedEdgeId = hitEdgeId;
    drawCanvasScene(state);
    if (!state.readonly) {
      items.push({ label: _ct('canvas.edit_label', 'Edit label'), action: () => { state.editingEdgeId = edge.id; drawCanvasScene(state); } });
      items.push({
        label: _ct('canvas.swap_direction', 'Swap direction'),
        action: () => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          [edge.fromNode, edge.toNode] = [edge.toNode, edge.fromNode];
          [edge.fromSide, edge.toSide] = [edge.toSide, edge.fromSide];
          [edge.fromEnd, edge.toEnd] = [edge.toEnd, edge.fromEnd];
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          drawCanvasScene(state);
        },
      });
      items.push(null);
      items.push({ label: _ct('canvas.delete', 'Delete'), danger: true, action: () => _canvasDeleteSelection(leafId, state) });
    }
    if (items.length) showContextMenu(ev.clientX, ev.clientY, items);
    return;
  }

  if (hitNode) {
    if (!(state._selection && state._selection.has(hitNode))) {
      state._selection = new Set([hitNode]);
      state._selectedEdgeId = null;
      drawCanvasScene(state);
    }
    const sel = Array.from(state._selection || []);
    if (!state.readonly) {
      if (typeof _canvasCutSelection === 'function') items.push({ label: _ct('canvas.cut', 'Cut'), shortcut: '⌘X', action: () => _canvasCutSelection(leafId, state) });
      if (typeof _canvasCopySelection === 'function') items.push({ label: _ct('canvas.copy', 'Copy'), shortcut: '⌘C', action: () => _canvasCopySelection(state) });
      items.push({ label: _ct('canvas.duplicate', 'Duplicate'), shortcut: '⌘D', action: () => _canvasDuplicateSelection(leafId, state) });
      if (sel.length === 1 && sel[0].type === 'text') {
        items.push({ label: _ct('canvas.convert_to_file', 'Convert to note'), action: () => _canvasConvertTextToFile(leafId, state, sel[0]) });
      }
      if (sel.length === 1 && sel[0].type === 'file' && typeof _canvasSwapNodeFile === 'function') {
        items.push({ label: _ct('canvas.swap_file', 'Swap file'), action: () => _canvasSwapNodeFile(leafId, state, sel[0]) });
      }
      if (sel.length > 1) {
        items.push({ label: _ct('canvas.group_selection', 'Group selection'), action: () => canvasAddGroup(leafId) });
      }
      items.push(null);
      items.push({
        label: _ct('canvas.bring_front', 'Bring to front'),
        action: () => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          for (const n of sel) n._zIndex = ++state._zCounter;
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          drawCanvasScene(state);
        },
      });
      items.push({
        label: _ct('canvas.send_back', 'Send to back'),
        action: () => {
          if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
          const minZ = Math.min(...(state.model.nodes || []).map(n => n._zIndex || 0), 1);
          for (const n of sel) n._zIndex = minZ - 1;
          if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
          drawCanvasScene(state);
        },
      });
      items.push(null);
      items.push({ label: _ct('canvas.delete', 'Delete'), danger: true, action: () => _canvasDeleteSelection(leafId, state) });
    }
    if (items.length) showContextMenu(ev.clientX, ev.clientY, items);
    return;
  }

  // Empty canvas background
  if (!state.readonly) {
    items.push({
      label: _ct('canvas.add_blank_card', 'Blank card'),
      action: () => {
        const d = CANVAS_CONFIG.defaultTextNode;
        _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'text', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, text: '', color: null }));
      },
    });
    items.push({ label: _ct('canvas.add_from_note', 'From note'), action: () => canvasAddFromNote(leafId) });
    items.push({ label: _ct('canvas.add_media', 'Media'), action: () => canvasAddMedia(leafId) });
    items.push({ label: _ct('canvas.add_link', 'Add web link'), action: () => canvasAddLink(leafId) });
    items.push({
      label: _ct('canvas.add_group', 'Add group'),
      action: () => {
        const d = CANVAS_CONFIG.defaultGroupNode;
        canvasAddGroup(leafId, { x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height });
      },
    });
    if (typeof _canvasPaste === 'function') {
      items.push({ label: _ct('canvas.paste', 'Paste'), shortcut: '⌘V', action: () => _canvasPaste(leafId, state, world) });
    }
    items.push(null);
  }
  items.push({
    label: _ct('canvas.select_all', 'Select all'),
    shortcut: '⌘A',
    action: () => {
      const all = (state.model && state.model.nodes) || [];
      state._selection = all.length ? new Set(all) : null;
      drawCanvasScene(state);
    },
  });
  items.push({
    label: _ct('canvas.zoom_fit', 'Zoom to fit'),
    shortcut: '⇧1',
    action: () => {
      const b = _Camera.computeNodeBounds(state.model.nodes);
      if (b) { _Camera.zoomToFit(state.view, state.wrapperEl, b, 48, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale }); drawCanvasScene(state); }
    },
  });
  showContextMenu(ev.clientX, ev.clientY, items);
}

function _openCanvasSubpathPicker(leafId, state, node) {
  if (!state || state.readonly || !node || node.type !== 'file') return;
  const host = state.menuContainerEl;
  if (!host) return;
  host.classList.remove('hidden');
  host.textContent = '';

  const pop = document.createElement('div');
  pop.className = 'canvas-menu canvas-subpath-popover';
  pop.addEventListener('pointerdown', e => e.stopPropagation());
  pop.addEventListener('mousedown', e => e.stopPropagation());

  const form = document.createElement('form');
  form.className = 'canvas-inline-prompt';
  const inp = document.createElement('input');
  inp.type = 'text';
  inp.className = 'canvas-inline-input';
  inp.placeholder = '#Heading or #^block';
  inp.value = node.subpath || '';
  inp.addEventListener('keydown', e => {
    e.stopPropagation();
    if (e.key === 'Escape') { e.preventDefault(); _canvasClosePrompt(state); }
  });
  const applySubpath = (val) => {
    if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
    node.subpath = (val || '').trim() || null;
    if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
    _canvasClosePrompt(state);
  };
  form.addEventListener('submit', e => { e.preventDefault(); e.stopPropagation(); applySubpath(inp.value); });
  form.appendChild(inp);
  pop.appendChild(form);

  const list = document.createElement('div');
  list.className = 'canvas-subpath-list';
  pop.appendChild(list);
  host.appendChild(pop);
  setTimeout(() => { if (inp.isConnected) { inp.focus(); inp.select(); } }, 0);

  if (node.file && window.__TAURI__ && typeof api !== 'undefined' && api.readFile) {
    api.readFile(node.file).then(raw => {
      if (!list.isConnected) return;
      const items = [];
      for (const line of String(raw || '').split(/\r?\n/)) {
        const hm = /^(#{1,6})\s+(.+?)\s*$/.exec(line);
        if (hm) items.push(`#${hm[2].replace(/\s+#*$/, '').trim()}`);
        const bm = /\s\^([A-Za-z0-9-]+)\s*$/.exec(line);
        if (bm) items.push(`#^${bm[1]}`);
        if (items.length >= 20) break;
      }
      if (!items.length) return;
      for (const sub of items) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'canvas-subpath-item';
        btn.textContent = sub;
        btn.addEventListener('click', e => { e.stopPropagation(); applySubpath(sub); });
        list.appendChild(btn);
      }
    }).catch(() => {});
  }
}

function _openCanvasGroupJumpMenu(state, anchorEl) {
  if (!state || !state.model) return;
  const groups = (state.model.nodes || []).filter(n => n.type === 'group');
  if (!groups.length || typeof showContextMenu !== 'function') return;
  const rect = anchorEl.getBoundingClientRect();
  const items = groups.map((g, idx) => ({
    label: (g.label && g.label.trim()) ? g.label.trim() : `Group ${idx + 1}`,
    action: () => {
      state._selection = new Set([g]);
      state._selectedEdgeId = null;
      _Camera.animateTo(state, { minX: g.x, minY: g.y, maxX: g.x + (g.width || 400), maxY: g.y + (g.height || 300), width: g.width || 400, height: g.height || 300 }, 48, { minScale: CANVAS_CONFIG.minScale, maxScale: CANVAS_CONFIG.maxScale });
    },
  }));
  showContextMenu(rect.left, rect.bottom + 6, items);
}
