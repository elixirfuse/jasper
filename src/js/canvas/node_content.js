/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/node_content.js
   DOM content rendering for text, link, and group nodes,
   plus shared Markdown/media security helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _canvasIsSafeRelPath(path) {
  if (typeof _isVaultRelativePath === 'function') return _isVaultRelativePath(path);
  if (typeof path !== 'string' || !path.length) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(path)) return false;
  if (path.startsWith('/') || path.startsWith('\\')) return false;
  if (path.split('/').includes('..') || path.includes('\\')) return false;
  return true;
}

function _canvasSafeHttpUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return null;
  try {
    const u = new URL(raw.trim());
    if (u.protocol === 'http:' || u.protocol === 'https:') return u.href;
  } catch (_e) { /* invalid URL */ }
  return null;
}

function _canvasResolveVaultFile(relPath) {
  if (!relPath || typeof VAULT === 'undefined' || !Array.isArray(VAULT)) return null;
  const exact = VAULT.find(f => f && f.rel_path === relPath);
  if (exact) return exact;
  const low = String(relPath).toLowerCase();
  const ci = VAULT.find(f => f && f.rel_path && f.rel_path.toLowerCase() === low);
  if (ci) return ci;
  const base = _canvasBasename(low);
  return VAULT.find(f => f && f.name && f.name.toLowerCase() === base) || null;
}

async function _canvasSafeVaultUrl(relPath) {
  if (!window.__TAURI__ || typeof api === 'undefined' || typeof api.getResourceUrl !== 'function') return null;
  if (!_canvasIsSafeRelPath(relPath)) return null;
  try { return await api.getResourceUrl(relPath); } catch (_e) { return null; }
}

async function _canvasRenderSanitizedMarkdown(targetEl, html, sourcePath, seqCheck) {
  if (!targetEl || !seqCheck()) return;
  if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(targetEl);
  if (typeof _sanitizeHtml === 'function') {
    targetEl.innerHTML = _sanitizeHtml(html);
  } else if (typeof DOMPurify !== 'undefined' && DOMPurify && DOMPurify.sanitize) {
    targetEl.innerHTML = DOMPurify.sanitize(html);
  } else {
    targetEl.textContent = html;
    return;
  }
  if (typeof _rewriteMediaSrcs === 'function') await _rewriteMediaSrcs(targetEl);
  if (!seqCheck() || !targetEl.isConnected) return;
  if (typeof runPostProcessors === 'function') {
    await runPostProcessors(targetEl, sourcePath || '');
  }
}

function _canvasBindMarkdownLinkClicks(containerEl) {
  if (!containerEl || containerEl._canvasLinksBound) return;
  containerEl._canvasLinksBound = true;
  containerEl.addEventListener('click', async (ev) => {
    const a = ev.target && ev.target.closest && ev.target.closest('a');
    if (!a) return;
    const wikilink = a.getAttribute('data-wikilink');
    const href = a.getAttribute('href') || '';
    if (wikilink) {
      ev.preventDefault();
      ev.stopPropagation();
      if (typeof api !== 'undefined' && api.resolveWikilink && typeof openFileInEditor === 'function') {
        const target = wikilink.split('|')[0].split('#')[0].trim();
        const resolved = await api.resolveWikilink(target).catch(() => null);
        if (resolved) openFileInEditor(_canvasBasename(resolved), resolved);
      }
      return;
    }
    if (href && !/^[a-z][a-z0-9+.-]*:/i.test(href) && !href.startsWith('#')) {
      ev.preventDefault();
      ev.stopPropagation();
      if (typeof openFileInEditor === 'function') {
        let clean = href.split('#')[0];
        try { clean = decodeURIComponent(clean); } catch (_e) { /* keep */ }
        openFileInEditor(_canvasBasename(clean), clean);
      }
    }
  });
}

function _canvasCommitActiveEdit(state) {
  if (!state || !state.wrapperEl) return false;
  let committed = false;

  if (state.editingNodeId) {
    const node = (state.model.nodes || []).find(n => n.id === state.editingNodeId);
    const ta = state.wrapperEl.querySelector('textarea.canvas-text-editor');
    const nextText = ta ? ta.value : null;
    state.editingNodeId = null;
    if (node && nextText !== null && nextText !== (node.text || '')) {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      node.text = nextText;
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(state.leafId);
      committed = true;
    }
  }

  if (state.editingEdgeId) {
    const edge = (state.model.edges || []).find(e => e.id === state.editingEdgeId);
    const labelEl = state.wrapperEl.querySelector('.canvas-path-label[contenteditable="true"]');
    const nextLabel = labelEl ? (labelEl.textContent || '').trim() : null;
    if (labelEl) labelEl.setAttribute('contenteditable', 'false');
    state.editingEdgeId = null;
    if (edge && nextLabel !== null && nextLabel !== (edge.label || '')) {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      edge.label = nextLabel || null;
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(state.leafId);
      committed = true;
    }
  }

  const grpLabel = state.wrapperEl.querySelector('.canvas-group-label[contenteditable="true"]');
  if (grpLabel) {
    const nodeEl = grpLabel.closest('.canvas-node');
    const group = nodeEl && (state.model.nodes || []).find(n => n.id === nodeEl.dataset.nodeId);
    const next = (grpLabel.textContent || '').trim();
    grpLabel.setAttribute('contenteditable', 'false');
    if (group && next !== (group.label || '')) {
      if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
      group.label = next;
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(state.leafId);
      committed = true;
    }
    grpLabel.classList.toggle('hidden', !group || !group.label);
    grpLabel.textContent = (group && group.label) || '';
  }

  return committed;
}

function _canvasEnsureNodeLabel(nodeEl, text, opts) {
  let labelEl = nodeEl.querySelector(':scope > .canvas-node-label');
  if (!text) {
    if (labelEl) labelEl.remove();
    return null;
  }
  if (!labelEl) {
    labelEl = document.createElement('div');
    labelEl.className = 'canvas-node-label';
    labelEl.addEventListener('click', (e) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      if (typeof labelEl._onCanvasLabelOpen === 'function') {
        e.stopPropagation();
        labelEl._onCanvasLabelOpen(e);
      }
    });
    labelEl.addEventListener('dblclick', (e) => {
      if (typeof labelEl._onCanvasLabelOpen === 'function') {
        e.stopPropagation();
        labelEl._onCanvasLabelOpen(e);
      }
    });
    nodeEl.appendChild(labelEl);
  }
  labelEl._onCanvasLabelOpen = (opts && opts.onOpen) || null;
  labelEl.textContent = '';
  if (opts && opts.missing) {
    const warn = document.createElement('span');
    warn.className = 'canvas-node-label-warn';
    warn.textContent = '⚠ ';
    labelEl.appendChild(warn);
  }
  labelEl.appendChild(document.createTextNode(text));
  return labelEl;
}

function _canvasRenderTextNode(state, node, nodeEl, contentEl, placeholderEl) {
  const isEditing = state.editingNodeId === node.id && !state.readonly;
  if (placeholderEl) placeholderEl.textContent = _canvasTruncate(node.text || '', 80);

  if (isEditing) {
    contentEl.dataset.contentKey = '__editing__';
    if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(contentEl);
    let ta = contentEl.querySelector(':scope > textarea.canvas-text-editor');
    if (!ta) {
      contentEl.textContent = '';
      ta = document.createElement('textarea');
      ta.className = 'canvas-text-editor';
      ta.value = node.text || '';
      const commit = () => {
        if (state.editingNodeId !== node.id) return;
        _canvasCommitActiveEdit(state);
        drawCanvasScene(state);
      };
      ta.addEventListener('pointerdown', e => e.stopPropagation());
      ta.addEventListener('mousedown', e => e.stopPropagation());
      ta.addEventListener('keydown', (e) => {
        e.stopPropagation();
        if (e.key === 'Escape') { e.preventDefault(); commit(); }
      });
      ta.addEventListener('blur', commit);
      contentEl.appendChild(ta);
      setTimeout(() => { if (ta.isConnected) { ta.focus(); ta.setSelectionRange(ta.value.length, ta.value.length); } }, 0);
    }
    return;
  }

  const key = `text:${node.text || ''}`;
  if (contentEl.dataset.contentKey === key) return;
  contentEl.dataset.contentKey = key;
  const seq = (contentEl._renderSeq = (contentEl._renderSeq || 0) + 1);
  if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(contentEl);
  contentEl.textContent = '';

  const mdDiv = document.createElement('div');
  mdDiv.className = 'canvas-node-markdown reading-view-body';
  contentEl.appendChild(mdDiv);
  _canvasBindMarkdownLinkClicks(mdDiv);

  const rawText = node.text || '';
  if (!rawText.trim()) {
    mdDiv.classList.add('is-empty');
    return;
  }

  if (window.__TAURI__ && typeof api !== 'undefined' && typeof api.renderMarkdownFragment === 'function') {
    const source = typeof _canvasPath === 'function' ? _canvasPath(state.leafId) : null;
    api.renderMarkdownFragment(rawText, source)
      .then(html => _canvasRenderSanitizedMarkdown(mdDiv, html, '', () => contentEl._renderSeq === seq && mdDiv.isConnected))
      .catch(() => {
        if (contentEl._renderSeq === seq) {
          mdDiv.classList.add('is-plaintext');
          mdDiv.textContent = rawText;
        }
      });
  } else {
    mdDiv.classList.add('is-plaintext');
    mdDiv.textContent = rawText;
  }
}

function _canvasRenderLinkNode(node, nodeEl, contentEl, placeholderEl) {
  const safeUrl = _canvasSafeHttpUrl(node.url);
  let hostLabel = node.url || 'Link';
  if (safeUrl) {
    try { hostLabel = new URL(safeUrl).hostname; } catch (_e) { /* keep */ }
  }
  _canvasEnsureNodeLabel(nodeEl, hostLabel, {
    onOpen: safeUrl ? () => {
      if (typeof isWebViewerEnabled === 'function' && isWebViewerEnabled() && typeof openUrlInWebViewer === 'function') {
        openUrlInWebViewer(safeUrl, { newTab: true });
      } else {
        const a = document.createElement('a');
        a.href = safeUrl;
        a.target = '_blank';
        a.rel = 'noopener noreferrer';
        a.click();
      }
    } : null,
  });
  if (placeholderEl) placeholderEl.textContent = hostLabel;

  const key = `link:${node.url || ''}`;
  if (contentEl.dataset.contentKey === key) return;
  contentEl.dataset.contentKey = key;
  contentEl.textContent = '';

  const card = document.createElement('div');
  card.className = 'canvas-link-card';
  const titleEl = document.createElement('div');
  titleEl.className = 'canvas-link-domain';
  titleEl.textContent = hostLabel;
  const urlEl = document.createElement('div');
  urlEl.className = 'canvas-link-url';
  urlEl.textContent = node.url || '';
  card.appendChild(titleEl);
  card.appendChild(urlEl);

  if (safeUrl) {
    const btn = document.createElement('a');
    btn.className = 'canvas-link-open';
    btn.href = safeUrl;
    btn.target = '_blank';
    btn.rel = 'noopener noreferrer';
    btn.textContent = typeof I18n !== 'undefined' ? I18n.t('canvas.open_link') : 'Open link';
    btn.addEventListener('pointerdown', e => e.stopPropagation());
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (typeof isWebViewerEnabled === 'function' && isWebViewerEnabled() && typeof openUrlInWebViewer === 'function') {
        e.preventDefault();
        openUrlInWebViewer(safeUrl, { newTab: true });
      }
    });
    card.appendChild(btn);
  } else if (node.url) {
    const badge = document.createElement('span');
    badge.className = 'canvas-link-invalid';
    badge.textContent = typeof I18n !== 'undefined' ? I18n.t('canvas.invalid_url') : 'Unsupported URL';
    card.appendChild(badge);
  }
  contentEl.appendChild(card);
}

function _canvasRenderGroupNode(state, node, nodeEl, contentEl) {
  let labelEl = nodeEl.querySelector(':scope > .canvas-group-label');
  if (!labelEl) {
    labelEl = document.createElement('div');
    labelEl.className = 'canvas-group-label';
    labelEl.spellcheck = false;
    labelEl.addEventListener('dblclick', (e) => {
      if (state.readonly) return;
      e.stopPropagation();
      labelEl.classList.remove('hidden');
      labelEl.setAttribute('contenteditable', 'true');
      labelEl.focus();
      const range = document.createRange();
      range.selectNodeContents(labelEl);
      const sel = window.getSelection();
      if (sel) { sel.removeAllRanges(); sel.addRange(range); }
    });
    labelEl.addEventListener('pointerdown', (e) => {
      if (labelEl.getAttribute('contenteditable') === 'true') e.stopPropagation();
    });
    labelEl.addEventListener('keydown', (e) => {
      if (labelEl.getAttribute('contenteditable') !== 'true') return;
      e.stopPropagation();
      if (!e.isComposing && (e.key === 'Enter' || e.key === 'Escape')) {
        e.preventDefault();
        labelEl.blur();
      }
    });
    labelEl.addEventListener('blur', () => {
      if (labelEl.getAttribute('contenteditable') !== 'true') return;
      _canvasCommitActiveEdit(state);
    });
    nodeEl.appendChild(labelEl);
  }

  if (labelEl.getAttribute('contenteditable') !== 'true') {
    labelEl.textContent = node.label || '';
    labelEl.classList.toggle('hidden', !node.label);
  }

  const resolvedHex = _canvasResolveColor(node.color, '');
  labelEl.classList.toggle('mod-foreground-light', !!resolvedHex && !_canvasIsLightColor(resolvedHex));
  labelEl.classList.toggle('mod-foreground-dark', !!resolvedHex && _canvasIsLightColor(resolvedHex));

  if (typeof _canvasApplyGroupBackground === 'function') _canvasApplyGroupBackground(node, contentEl);
}

function renderCanvasNodeContent(state, node, nodeEl, isPlaceholder) {
  const contentEl = nodeEl.querySelector(':scope > .canvas-node-container > .canvas-node-content');
  const placeholderEl = nodeEl.querySelector(':scope > .canvas-node-container > .canvas-node-placeholder');
  if (!contentEl) return;

  if (node.type === 'group') { _canvasRenderGroupNode(state, node, nodeEl, contentEl); return; }
  if (isPlaceholder) {
    if (contentEl.dataset.contentKey) {
      if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(contentEl);
      contentEl.textContent = '';
      delete contentEl.dataset.contentKey;
    }
    if (placeholderEl) {
      if (node.type === 'text') placeholderEl.textContent = _canvasTruncate(node.text || '', 60);
      else if (node.type === 'file') placeholderEl.textContent = _canvasBasename(node.file) || 'File';
      else if (node.type === 'link') placeholderEl.textContent = node.url || 'Link';
    }
    return;
  }

  if (node.type === 'text') _canvasRenderTextNode(state, node, nodeEl, contentEl, placeholderEl);
  else if (node.type === 'file' && typeof _canvasRenderFileNode === 'function') _canvasRenderFileNode(state, node, nodeEl, contentEl, placeholderEl);
  else if (node.type === 'link') _canvasRenderLinkNode(node, nodeEl, contentEl, placeholderEl);
}
