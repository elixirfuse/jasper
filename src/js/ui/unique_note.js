/* ═══════════════════════════════════════════════════════
   JASPER UI — unique_note.js
   Obsidian Unique Note Creator (`zk-prefixer` parity):
   - Create unique timestamped note (configurable folder, template, format)
   - Collision stepping across ['m','h','d','w','M','y']
   - Add unique internal link `[[<id>]]` at cursor / around selection
   ═══════════════════════════════════════════════════════ */

'use strict';

const UNIQUE_NOTE_DEFAULT_FORMAT = 'YYYYMMDDHHmm';

function isUniqueNoteEnabled() {
  return !!(state.corePluginStates && state.corePluginStates['unique-note-creator']);
}

function _addDateUnit(date, amount, unit) {
  const d = new Date(date.getTime());
  switch (unit) {
    case 'm': d.setMinutes(d.getMinutes() + amount); break;
    case 'h': d.setHours(d.getHours() + amount); break;
    case 'd': d.setDate(d.getDate() + amount); break;
    case 'w': d.setDate(d.getDate() + amount * 7); break;
    case 'M': d.setMonth(d.getMonth() + amount); break;
    case 'y': d.setFullYear(d.getFullYear() + amount); break;
    default: break;
  }
  return d;
}

// Pure unique-stem generator matching Obsidian's `getUniquePath`:
// Checks `existingNames.some(n => n.startsWith(candidate))`. On collision,
// finds the smallest unit in ['m','h','d','w','M','y'] that changes the
// formatted timestamp and steps forward until unique (or returns null).
function generateUniqueNoteName(format, existingNames, suffix, nowDate) {
  const fmt = (typeof format === 'string' && format.trim()) ? format.trim() : UNIQUE_NOTE_DEFAULT_FORMAT;
  const now = nowDate instanceof Date ? nowDate : new Date();
  const cleanSuffix = String(suffix || '').trim();
  const names = Array.isArray(existingNames) ? existingNames : [];
  const collides = (cand) => names.some(n => n.startsWith(cand));

  let candidate = typeof dtFormat === 'function' ? dtFormat(now, fmt) : fmt;
  if (cleanSuffix) candidate = `${candidate} ${cleanSuffix}`;
  if (!collides(candidate)) return candidate;

  let stepUnit = '';
  for (const unit of ['m', 'h', 'd', 'w', 'M', 'y']) {
    let probe = dtFormat(_addDateUnit(now, 1, unit), fmt);
    if (cleanSuffix) probe = `${probe} ${cleanSuffix}`;
    if (probe !== candidate) {
      stepUnit = unit;
      break;
    }
  }
  if (!stepUnit) return null;

  let cursor = new Date(now.getTime());
  for (let i = 0; i < 10000; i++) {
    cursor = _addDateUnit(cursor, 1, stepUnit);
    let next = dtFormat(cursor, fmt);
    if (cleanSuffix) next = `${next} ${cleanSuffix}`;
    if (!collides(next)) return next;
  }
  return null;
}

function _expandUniqueNoteTemplate(tplText, title, nowDate) {
  const vc = state.vaultConfig || {};
  const defDate = vc.template_date_format || 'YYYY-MM-DD';
  const defTime = vc.template_time_format || 'HH:mm';
  const d = nowDate instanceof Date ? nowDate : new Date();
  let out = String(tplText || '').replace(/\{\{title\}\}/gi, title);
  out = out.replace(/\{\{(date|time)(?::(.*?))?\}\}/gi, (_, kind, fmt) => {
    const f = fmt && fmt.trim() ? fmt : (kind.toLowerCase() === 'date' ? defDate : defTime);
    return typeof dtFormat === 'function' ? dtFormat(d, f) : f;
  });
  return out;
}

function _focusInlineTitleEnd(leafId) {
  const el = _leafEl(leafId, 'inline-title');
  if (!el) return;
  setTimeout(() => {
    el.focus();
    const range = document.createRange();
    range.selectNodeContents(el);
    range.collapse(false);
    const sel = window.getSelection();
    if (sel) {
      sel.removeAllRanges();
      sel.addRange(range);
    }
  }, 60);
}

async function createUniqueNote(opts) {
  if (!isUniqueNoteEnabled()) return null;
  const vc = state.vaultConfig || {};
  const fmt = vc.unique_note_format || UNIQUE_NOTE_DEFAULT_FORMAT;
  const existingNames = VAULT.filter(n => n.type === 'file').map(n => n.name);
  const now = new Date();
  const stem = generateUniqueNoteName(fmt, existingNames, '', now);
  if (!stem) {
    showToast(I18n.t('unique_note.failed_generate', { format: fmt }));
    return null;
  }

  let folderPrefix = '';
  const cfgFolder = typeof vc.unique_note_folder === 'string' ? vc.unique_note_folder.trim().replace(/^\/+|\/+$/g, '') : '';
  if (cfgFolder) {
    const exists = VAULT.some(n => n.type === 'folder' && n.rel_path === cfgFolder);
    if (!exists) {
      showToast(I18n.t('unique_note.folder_not_found', { folder: cfgFolder }));
      return null;
    }
    folderPrefix = cfgFolder + '/';
  } else if (vc.default_note_location === 'current') {
    const tab = typeof _activeTab === 'function' ? _activeTab() : null;
    if (tab && tab.path && tab.path.includes('/')) {
      folderPrefix = tab.path.slice(0, tab.path.lastIndexOf('/') + 1);
    }
  }

  let content = '';
  const cfgTpl = typeof vc.unique_note_template === 'string' ? vc.unique_note_template.trim().replace(/^\/+/, '') : '';
  if (cfgTpl) {
    const tplPath = /\.md$/i.test(cfgTpl) ? cfgTpl : `${cfgTpl}.md`;
    const tplNode = VAULT.find(n => n.type === 'file' && n.rel_path === tplPath);
    if (!tplNode) {
      showToast(I18n.t('unique_note.template_not_found', { template: tplPath }));
      return null;
    }
    try {
      const rawTpl = await api.readFile(tplPath);
      content = _expandUniqueNoteTemplate(rawTpl, stem, now);
    } catch (err) {
      showToast(I18n.t('unique_note.template_not_found', { template: tplPath }));
      return null;
    }
  }

  const relPath = `${folderPrefix}${stem}.md`;
  try {
    const node = await api.createNote(relPath, content);
    if (folderPrefix) {
      // VAULT is depth-first: a nested node at the end shows under the wrong
      // folder. Awaited, because the next name is checked against VAULT.
      await reloadVaultTree();
    } else {
      VAULT.push({ type: 'file', name: `${stem}.md`, depth: 0, rel_path: node.rel_path });
      if (typeof renderFileTree === 'function') renderFileTree();
    }
    await openFileInEditor(stem, node.rel_path, null, { newTab: !!(opts && opts.newTab) });
    const tab = typeof _activeTab === 'function' ? _activeTab() : null;
    if (tab && tab.readingView && typeof setViewMode === 'function') setViewMode('editing');
    const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    if (leaf) _focusInlineTitleEnd(leaf.id);
    return node;
  } catch (err) {
    showToast(I18n.t('unique_note.create_failed', { message: (err && (err.message || err.code)) || String(err) }));
    return null;
  }
}

function insertUniqueInternalLink() {
  if (!isUniqueNoteEnabled()) return false;
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  const handle = leaf && typeof getEditorHandle === 'function' ? getEditorHandle(leaf.id) : null;
  const view = handle && typeof handle._view === 'function' ? handle._view() : null;
  if (!view) return false;

  const vc = state.vaultConfig || {};
  const fmt = vc.unique_note_format || UNIQUE_NOTE_DEFAULT_FORMAT;
  const existingNames = VAULT.filter(n => n.type === 'file').map(n => n.name);
  const ES = (window.JasperEditor && window.JasperEditor.EditorSelection) || view.state.selection.constructor;
  const now = new Date();

  const tr = view.state.changeByRange(range => {
    const selText = view.state.sliceDoc(range.from, range.to);
    const id = generateUniqueNoteName(fmt, existingNames, selText, now);
    if (!id) return { range };
    existingNames.push(id + '.md');
    const insert = `[[${id}]]`;
    const nextRange = range.empty
      ? ES.cursor(range.from + insert.length)
      : ES.range(range.from + 2, range.from + 2 + id.length);
    return { changes: { from: range.from, to: range.to, insert }, range: nextRange };
  });
  view.dispatch(tr);
  view.focus();
  return true;
}
