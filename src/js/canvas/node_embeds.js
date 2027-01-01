/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/node_embeds.js
   File-node embed rendering (Markdown, subpaths, images,
   video, audio, PDFs, nested .canvas boards).
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CANVAS_IMG_EXTS = new Set(['png', 'jpg', 'jpeg', 'gif', 'svg', 'webp', 'bmp', 'avif']);
const _CANVAS_VID_EXTS = new Set(['mp4', 'mov', 'webm']);
const _CANVAS_AUD_EXTS = new Set(['mp3', 'wav', 'ogg', 'm4a', 'flac']);
const _CANVAS_MD_EXTS = new Set(['md', 'markdown']);

function _canvasRenderMiniBoard(svgEl, model) {
  const ns = 'http://www.w3.org/2000/svg';
  const bounds = _Camera.computeNodeBounds(model.nodes);
  if (!bounds) return;
  const pad = 24;
  svgEl.setAttribute('viewBox', `${bounds.minX - pad} ${bounds.minY - pad} ${bounds.width + pad * 2} ${bounds.height + pad * 2}`);
  const byId = Object.create(null);
  for (const n of model.nodes) byId[n.id] = n;
  for (const e of model.edges) {
    const a = byId[e.fromNode], b = byId[e.toNode];
    if (!a || !b) continue;
    const bez = _canvasEdgeBezier(a, b, e);
    const p = document.createElementNS(ns, 'path');
    p.setAttribute('d', bez.d);
    p.setAttribute('class', 'canvas-mini-edge');
    svgEl.appendChild(p);
  }
  for (const n of model.nodes) {
    const r = document.createElementNS(ns, 'rect');
    r.setAttribute('x', String(n.x));
    r.setAttribute('y', String(n.y));
    r.setAttribute('width', String(n.width));
    r.setAttribute('height', String(n.height));
    r.setAttribute('rx', '6');
    r.setAttribute('class', n.type === 'group' ? 'canvas-mini-group' : 'canvas-mini-node');
    svgEl.appendChild(r);
  }
}

function _canvasRenderFileNode(state, node, nodeEl, contentEl, placeholderEl) {
  const filePath = node.file || '';
  const subpath = node.subpath || '';
  const ext = _canvasFileExt(filePath);
  const base = _canvasBasename(filePath) || (typeof I18n !== 'undefined' ? I18n.t('canvas.missing_file') : 'File');
  const shortName = _CANVAS_MD_EXTS.has(ext) ? base.replace(/\.(md|markdown)$/i, '') : base;
  const labelText = subpath && _CANVAS_MD_EXTS.has(ext) ? `${shortName} › ${subpath.replace(/^#/, '')}` : shortName;
  const vaultKnown = typeof VAULT !== 'undefined' && Array.isArray(VAULT) && VAULT.length > 0;
  const entry = vaultKnown ? _canvasResolveVaultFile(filePath) : null;
  const resolvedPath = entry ? entry.rel_path : filePath;
  const isMissing = vaultKnown && !entry;

  _canvasEnsureNodeLabel(nodeEl, labelText, {
    missing: isMissing,
    onOpen: (!isMissing && resolvedPath) ? () => {
      if (typeof openFileInEditor === 'function') openFileInEditor(_canvasBasename(resolvedPath), resolvedPath);
    } : null,
  });
  if (placeholderEl) placeholderEl.textContent = labelText;

  const key = `file:${resolvedPath}|${subpath}|${isMissing ? 'm' : 'ok'}`;
  if (contentEl.dataset.contentKey === key) return;
  contentEl.dataset.contentKey = key;
  const seq = (contentEl._renderSeq = (contentEl._renderSeq || 0) + 1);
  if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(contentEl);
  contentEl.textContent = '';

  if (isMissing || !resolvedPath) {
    const miss = document.createElement('div');
    miss.className = 'canvas-file-fallback';
    miss.textContent = resolvedPath || labelText;
    contentEl.appendChild(miss);
    return;
  }

  if (_CANVAS_MD_EXTS.has(ext)) {
    const mdDiv = document.createElement('div');
    mdDiv.className = 'canvas-node-markdown reading-view-body';
    contentEl.appendChild(mdDiv);
    _canvasBindMarkdownLinkClicks(mdDiv);

    if (window.__TAURI__ && typeof api !== 'undefined') {
      const fetchHtml = subpath && api.readFile && api.renderMarkdownFragment
        ? api.readFile(resolvedPath).then(raw => api.renderMarkdownFragment(_canvasExtractSubpath(raw, subpath), resolvedPath))
        : (api.renderMarkdown ? api.renderMarkdown(resolvedPath) : Promise.reject());
      fetchHtml
        .then(html => _canvasRenderSanitizedMarkdown(mdDiv, html, resolvedPath, () => contentEl._renderSeq === seq && mdDiv.isConnected))
        .catch(() => {
          if (contentEl._renderSeq === seq) {
            mdDiv.classList.add('is-plaintext');
            mdDiv.textContent = labelText;
          }
        });
    } else {
      mdDiv.classList.add('is-plaintext');
      mdDiv.textContent = labelText;
    }
    return;
  }

  if (_CANVAS_IMG_EXTS.has(ext) || _CANVAS_VID_EXTS.has(ext) || _CANVAS_AUD_EXTS.has(ext)) {
    const wrap = document.createElement('div');
    wrap.className = 'canvas-media-embed' + (_CANVAS_AUD_EXTS.has(ext) ? ' is-audio' : '');
    contentEl.appendChild(wrap);
    _canvasSafeVaultUrl(resolvedPath).then(url => {
      if (contentEl._renderSeq !== seq || !wrap.isConnected) return;
      if (!url) { wrap.textContent = base; return; }
      if (_CANVAS_IMG_EXTS.has(ext)) {
        const img = document.createElement('img');
        img.className = 'canvas-media-img';
        img.draggable = false;
        img.alt = base;
        img.addEventListener('load', () => {
          if (img.naturalHeight > 0) node._aspectRatio = img.naturalWidth / img.naturalHeight;
        });
        img.src = url;
        wrap.appendChild(img);
      } else if (_CANVAS_VID_EXTS.has(ext)) {
        const vid = document.createElement('video');
        vid.className = 'canvas-media-video';
        vid.controls = true;
        vid.playsInline = true;
        vid.src = url;
        wrap.appendChild(vid);
      } else {
        const aud = document.createElement('audio');
        aud.className = 'canvas-media-audio';
        aud.controls = true;
        aud.src = url;
        wrap.appendChild(aud);
      }
    });
    return;
  }

  if (ext === 'pdf') {
    // Page 1 through the shared pdf.js rasterizer (postprocessors/pdf.js):
    // no scripting, no links, no <iframe> (the app embeds no frames, and
    // `jasper-vault://` replies carry `X-Frame-Options: DENY`).
    const fallback = () => {
      const fb = document.createElement('div');
      fb.className = 'canvas-file-fallback';
      fb.textContent = `PDF: ${base}`;
      contentEl.appendChild(fb);
    };
    _canvasSafeVaultUrl(resolvedPath)
      .then(url => (url && typeof window._renderPdfPreview === 'function' ? window._renderPdfPreview(url) : null))
      .then(canvas => {
        if (contentEl._renderSeq !== seq || !contentEl.isConnected) return;
        if (!canvas) { fallback(); return; }
        canvas.classList.add('canvas-pdf-page');
        contentEl.appendChild(canvas);
      })
      .catch(() => { if (contentEl._renderSeq === seq && contentEl.isConnected) fallback(); });
    return;
  }

  if (ext === 'canvas' && window.__TAURI__ && typeof api !== 'undefined' && api.readFile) {
    api.readFile(resolvedPath).then(raw => {
      if (contentEl._renderSeq !== seq || !contentEl.isConnected) return;
      try {
        const subModel = parseCanvasFile(raw);
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        svg.setAttribute('class', 'canvas-embed-preview');
        _canvasRenderMiniBoard(svg, subModel);
        contentEl.appendChild(svg);
      } catch (_e) {
        const fb = document.createElement('div');
        fb.className = 'canvas-file-fallback';
        fb.textContent = base;
        contentEl.appendChild(fb);
      }
    }).catch(() => {});
    return;
  }

  if (ext === 'base' && window.__TAURI__ && typeof api !== 'undefined' && api.queryBase) {
    api.queryBase(resolvedPath, null).then(res => {
      if (contentEl._renderSeq !== seq || !contentEl.isConnected) return;
      const rows = Array.isArray(res && res.rows) ? res.rows.slice(0, 10) : [];
      const cols = Array.isArray(res && res.columns) && res.columns.length ? res.columns.slice(0, 5) : ['file.name'];
      const tbl = document.createElement('table');
      tbl.className = 'canvas-base-preview';
      const thead = document.createElement('thead');
      const hr = document.createElement('tr');
      for (const c of cols) {
        const th = document.createElement('th');
        th.textContent = c.replace(/^(?:file|note)\./, '');
        hr.appendChild(th);
      }
      thead.appendChild(hr);
      tbl.appendChild(thead);
      const tbody = document.createElement('tbody');
      for (const r of rows) {
        const tr = document.createElement('tr');
        for (const c of cols) {
          const td = document.createElement('td');
          const v = r && r.values ? r.values[c] : '';
          td.textContent = Array.isArray(v) ? v.join(', ') : (v == null ? '' : String(v));
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
      tbl.appendChild(tbody);
      contentEl.appendChild(tbl);
    }).catch(() => {
      if (contentEl._renderSeq === seq) {
        const fb = document.createElement('div');
        fb.className = 'canvas-file-fallback';
        fb.textContent = labelText;
        contentEl.appendChild(fb);
      }
    });
    return;
  }

  const fb = document.createElement('div');
  fb.className = 'canvas-file-fallback';
  fb.textContent = labelText;
  contentEl.appendChild(fb);
}

function _canvasApplyGroupBackground(node, contentEl) {
  const bgKey = `group:${node.background || ''}|${node.backgroundStyle || ''}`;
  if (contentEl.dataset.contentKey === bgKey) return;
  contentEl.dataset.contentKey = bgKey;
  const seq = (contentEl._renderSeq = (contentEl._renderSeq || 0) + 1);
  if (!node.background) {
    contentEl.style.backgroundImage = '';
    contentEl.style.backgroundRepeat = '';
    contentEl.style.backgroundPosition = '';
    contentEl.style.backgroundSize = '';
    node._aspectRatio = 0;
    return;
  }
  _canvasSafeVaultUrl(node.background).then(url => {
    if (contentEl._renderSeq !== seq || !contentEl.isConnected) return;
    if (!url) { contentEl.style.backgroundImage = ''; return; }
    contentEl.style.backgroundImage = `url("${url.replace(/"/g, '\\"')}")`;
    if (node.backgroundStyle === 'repeat') {
      contentEl.style.backgroundRepeat = 'repeat';
      contentEl.style.backgroundPosition = 'top left';
      contentEl.style.backgroundSize = 'auto';
    } else {
      contentEl.style.backgroundRepeat = 'no-repeat';
      contentEl.style.backgroundPosition = 'center center';
      contentEl.style.backgroundSize = 'cover';
    }
    if (node.backgroundStyle === 'ratio') {
      const probe = new Image();
      probe.onload = () => { if (probe.naturalHeight > 0) node._aspectRatio = probe.naturalWidth / probe.naturalHeight; };
      probe.src = url;
    } else {
      node._aspectRatio = 0;
    }
  });
}

function _canvasUniqueMdPath(baseName) {
  const existing = new Set(
    (typeof VAULT !== 'undefined' && Array.isArray(VAULT))
      ? VAULT.filter(f => f && f.rel_path).map(f => f.rel_path.toLowerCase())
      : []
  );
  let cand = `${baseName}.md`;
  let idx = 1;
  while (existing.has(cand.toLowerCase())) cand = `${baseName} ${idx++}.md`;
  return cand;
}

async function _canvasConvertTextToFile(leafId, state, node) {
  if (state.readonly || !node || node.type !== 'text') return;
  const firstLine = String(node.text || '').split(/\r?\n/).map(s => s.trim()).find(Boolean) || 'Untitled';
  const safeBase = firstLine.replace(/[\\/:*?"<>|#^[\]]+/g, ' ').trim().slice(0, 60) || 'Untitled';
  const relPath = _canvasUniqueMdPath(safeBase);
  if (!window.__TAURI__ || typeof api === 'undefined' || typeof api.createNote !== 'function') {
    if (typeof showToast === 'function') showToast(_ct('canvas.convert_requires_vault', 'Convert to note requires an active vault'));
    return;
  }
  try {
    // Not writeFile: that one only overwrites a file that already exists.
    await api.createNote(relPath, node.text || '');
    if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
    node.type = 'file';
    node.file = relPath;
    node.subpath = null;
    delete node.text;
    const nodeEl = state._nodeEls && state._nodeEls.get(node.id);
    if (nodeEl) nodeEl.dataset.nodeType = 'file';
    if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
    if (typeof refreshFileTree === 'function') refreshFileTree();
    drawCanvasScene(state);
  } catch (err) {
    if (typeof showToast === 'function') {
      const reason = err && (err.message || err.code) || err;
      const msg = typeof I18n !== 'undefined' && I18n.t
        ? I18n.t('canvas.convert_failed', { reason })
        : `Convert failed: ${reason}`;
      showToast(msg);
    }
  }
}

function _canvasSwapNodeFile(leafId, state, node) {
  if (!state || state.readonly || !node || node.type !== 'file' || typeof openQuickSwitcher !== 'function') return;
  openQuickSwitcher({
    filter: () => true,
    onPick: (f) => {
      if (!f || !f.rel_path) return;
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      node.file = f.rel_path;
      node.subpath = null;
      node._aspectRatio = 0; // the old image's; a new image sets its own on load
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      drawCanvasScene(state);
    },
  });
}
