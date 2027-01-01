/* ═══════════════════════════════════════════════════════
   JASPER UI — sidebar_views_content.js
   The built-in sidebar views registered with sidebar_views.js:
   Outline, Outgoing links, Tags, Properties (vault-wide) and Bookmarks.
   All vault-derived text goes through _escapeHtml before innerHTML.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _SV_ICONS = {
  outline: '<svg viewBox="0 0 24 24"><line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><line x1="3" y1="6" x2="3.01" y2="6"/><line x1="3" y1="12" x2="3.01" y2="12"/><line x1="3" y1="18" x2="3.01" y2="18"/></svg>',
  outgoing: '<svg viewBox="0 0 24 24"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg>',
  tags: '<svg viewBox="0 0 24 24"><path d="M20.59 13.41l-7.17 7.17a2 2 0 0 1-2.83 0L2 12V2h10l8.59 8.59a2 2 0 0 1 0 2.82z"/><line x1="7" y1="7" x2="7.01" y2="7"/></svg>',
  properties: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="2"/><line x1="7" y1="9" x2="11" y2="9"/><line x1="13" y1="9" x2="17" y2="9"/><line x1="7" y1="15" x2="11" y2="15"/><line x1="13" y1="15" x2="17" y2="15"/></svg>',
  bookmarks: '<svg viewBox="0 0 24 24"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/></svg>',
};

function _svEmpty(key) {
  return `<div class="empty-state" data-i18n-text="${key}">${_escapeHtml(I18n.t(key))}</div>`;
}

// ── Outline ────────────────────────────────────────────────
// Pure: ATX headings with 1-based line numbers. Skips a leading YAML
// frontmatter block and fenced code (``` / ~~~, toggled only at line start,
// matching the Rust scanner's fence rule). Exposed for headless tests.
function _parseOutline(text) {
  const out = [];
  if (typeof text !== 'string' || !text) return out;
  const lines = text.split(/\r?\n/);
  let i = 0;
  if (/^\uFEFF?---\s*$/.test(lines[0] || '')) {
    for (i = 1; i < lines.length; i++) {
      if (/^(---|\.\.\.)\s*$/.test(lines[i])) { i++; break; }
    }
    if (i >= lines.length) i = 0; // unterminated: not frontmatter
  }
  let fence = null;
  for (; i < lines.length; i++) {
    const line = lines[i];
    const f = /^(```+|~~~+)/.exec(line);
    if (f) {
      if (!fence) fence = f[1][0];
      else if (f[1][0] === fence) fence = null;
      continue;
    }
    if (fence) continue;
    const m = /^(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$/.exec(line);
    if (m) out.push({ level: m[1].length, text: m[2], line: i + 1 });
  }
  return out;
}

async function _renderOutline(body, ctx) {
  if (!ctx.path) { body.innerHTML = _svEmpty('sidebar_views.open_note_prompt'); return; }
  let text = ctx.content;
  if (text == null && window.__TAURI__) text = await api.readFile(ctx.path);
  if (!ctx.isCurrent()) return;
  const heads = _parseOutline(text || '');
  if (!heads.length) { body.innerHTML = _svEmpty('outline.no_headings'); return; }
  const min = Math.min(...heads.map(h => h.level));
  body.innerHTML = heads.map(h =>
    `<div class="sidebar-view-item outline-item" tabindex="0" style="--outline-depth:${h.level - min}" ` +
    `data-path="${_escapeHtml(ctx.path)}" data-line="${h.line}">${_escapeHtml(h.text)}</div>`).join('');
}

// ── Outgoing links ─────────────────────────────────────────
async function _renderOutgoing(body, ctx) {
  if (!ctx.path) { body.innerHTML = _svEmpty('sidebar_views.open_note_prompt'); return; }
  if (!window.__TAURI__) return;
  const meta = await api.getFileMetadata(ctx.path);
  const links = Array.isArray(meta && meta.links) ? meta.links : [];
  // Dedupe by target. get_file_metadata already resolves each link in Rust
  // (`resolved`), so this view costs one IPC call, not one per link; the
  // per-link fallback only runs against a backend that predates the field.
  const seen = new Map();
  for (const l of links) if (l && l.link && !seen.has(l.link)) seen.set(l.link, l);
  const rows = await Promise.all([...seen.values()].map(async l => {
    if ('resolved' in l) return { l, resolved: l.resolved || null };
    let resolved = null;
    try { resolved = await api.resolveWikilink(l.link, ctx.path); } catch (_) { /* treat as unresolved */ }
    return { l, resolved };
  }));
  if (!ctx.isCurrent()) return;
  if (!rows.length) { body.innerHTML = _svEmpty('outgoing.no_links'); return; }
  rows.sort((a, b) => (!!b.resolved - !!a.resolved) || a.l.link.localeCompare(b.l.link));
  body.innerHTML = rows.map(({ l, resolved }) => {
    const label = _escapeHtml(l.display || l.link);
    if (!resolved) {
      return `<div class="sidebar-view-item outgoing-item is-unresolved" title="${_escapeHtml(I18n.t('outgoing.unresolved'))}">${label}</div>`;
    }
    return `<div class="sidebar-view-item outgoing-item" tabindex="0" data-path="${_escapeHtml(resolved)}">${label}</div>`;
  }).join('');
}

// ── Tags (vault-wide) ─────────────────────────────────────
// Pure: [{path, tags}] -> sorted [{tag, count}] where count = files using the
// tag (case-insensitive grouping, first-seen casing kept). Exposed for tests.
function _aggregateTags(fileTags) {
  const map = new Map();
  for (const ft of Array.isArray(fileTags) ? fileTags : []) {
    const uniq = new Set();
    for (const t of Array.isArray(ft && ft.tags) ? ft.tags : []) {
      const key = String(t).toLowerCase();
      if (uniq.has(key)) continue;
      uniq.add(key);
      const cur = map.get(key);
      if (cur) cur.count++;
      else map.set(key, { tag: String(t), count: 1 });
    }
  }
  return [...map.values()].sort((a, b) => a.tag.toLowerCase().localeCompare(b.tag.toLowerCase()));
}

async function _renderTags(body, ctx) {
  if (!window.__TAURI__) return;
  const tags = _aggregateTags(await api.getFileTags());
  if (!ctx.isCurrent()) return;
  if (!tags.length) { body.innerHTML = _svEmpty('tags_view.empty'); return; }
  body.innerHTML = tags.map(t =>
    `<div class="sidebar-view-item count-item" tabindex="0" draggable="true" data-search="${_escapeHtml('tag:#' + t.tag)}">` +
    `<span class="count-item-label">#${_escapeHtml(t.tag)}</span><span class="count-item-badge">${t.count}</span></div>`).join('');
}

// ── Properties (vault-wide) ────────────────────────────────
async function _renderAllProperties(body, ctx) {
  if (!window.__TAURI__) return;
  const props = await api.getAllProperties();
  if (!ctx.isCurrent()) return;
  if (!Array.isArray(props) || !props.length) { body.innerHTML = _svEmpty('properties_view.empty'); return; }
  body.innerHTML = props.map(p =>
    `<div class="sidebar-view-item count-item" tabindex="0" data-search="${_escapeHtml('[' + p.key + ']')}">` +
    `<span class="count-item-label">${_escapeHtml(p.key)}</span><span class="count-item-badge">${Number(p.count) || 0}</span></div>`).join('');
}

// ── Bookmarks (persisted .jasper/bookmarks.json) ──────────
// state.bookmarkItems mirrors the file's `items` array; state.bookmarks (the
// legacy Set of file paths) is kept in sync for existing callers.
async function loadBookmarks() {
  state.bookmarkItems = [];
  if (window.__TAURI__) {
    try { state.bookmarkItems = await api.getBookmarks(); } catch (_) { state.bookmarkItems = []; }
  }
  _syncBookmarkSet();
  refreshSidebarViews('bookmarks');
}

function _syncBookmarkSet() {
  state.bookmarks = new Set();
  const walk = (items) => {
    for (const it of items || []) {
      if (it.type === 'file' && typeof it.path === 'string') state.bookmarks.add(it.path);
      if (it.type === 'group') walk(it.items);
    }
  };
  walk(state.bookmarkItems);
}

function _saveBookmarkItems() {
  _syncBookmarkSet();
  if (window.__TAURI__) api.setBookmarks(state.bookmarkItems).catch(err => showToast(String(err && err.message || err)));
  refreshSidebarViews('bookmarks');
}

// Toggle a file bookmark. Removing takes it out of groups too (a group left
// empty stays); adding puts it at the top level. Returns true if now bookmarked.
function toggleBookmarkForPath(path) {
  if (!Array.isArray(state.bookmarkItems)) state.bookmarkItems = [];
  let removed = false;
  const drop = (items) => {
    for (let i = items.length - 1; i >= 0; i--) {
      const it = items[i];
      if (it.type === 'file' && it.path === path) { items.splice(i, 1); removed = true; }
      else if (it.type === 'group' && Array.isArray(it.items)) drop(it.items);
    }
  };
  drop(state.bookmarkItems);
  if (!removed) state.bookmarkItems.push({ type: 'file', ctime: Date.now(), path });
  _saveBookmarkItems();
  return !removed;
}

// A file or folder was renamed: bookmarks of any type that name it, or
// something under it, follow. Saves only on a match: a pop-out window holds no
// bookmarks and would write an empty list over the vault's file.
function remapBookmarksForRename(oldRel, newRel) {
  const prefix = oldRel + '/';
  let changed = false;
  const walk = (items) => {
    for (const it of Array.isArray(items) ? items : []) {
      if (!it) continue;
      if (typeof it.path === 'string' && (it.path === oldRel || it.path.startsWith(prefix))) {
        it.path = newRel + it.path.slice(oldRel.length);
        changed = true;
      }
      if (it.type === 'group') walk(it.items);
    }
  };
  walk(state.bookmarkItems);
  if (changed) _saveBookmarkItems();
}

function _bookmarkRowsHtml(items, depth) {
  return (items || []).map((it, i) => {
    const pad = `style="--outline-depth:${depth}"`;
    const title = typeof it.title === 'string' && it.title ? it.title : null;
    if (it.type === 'group') {
      return `<div class="sidebar-view-group" ${pad}>${_escapeHtml(title || I18n.t('bookmarks.group'))}</div>` +
        _bookmarkRowsHtml(it.items, depth + 1);
    }
    if (it.type === 'file' && typeof it.path === 'string') {
      return `<div class="sidebar-view-item" tabindex="0" ${pad} data-path="${_escapeHtml(it.path)}" data-bookmark-path="${_escapeHtml(it.path)}">${_escapeHtml(title || _basename(it.path))}</div>`;
    }
    if (it.type === 'heading' && typeof it.path === 'string') {
      const sub = typeof it.subpath === 'string' ? it.subpath : '';
      return `<div class="sidebar-view-item" tabindex="0" ${pad} data-path="${_escapeHtml(it.path)}">${_escapeHtml(title || (_basename(it.path) + sub))}</div>`;
    }
    if (it.type === 'search' && typeof it.query === 'string') {
      return `<div class="sidebar-view-item" tabindex="0" ${pad} data-search="${_escapeHtml(it.query)}">${_escapeHtml(title || it.query)}</div>`;
    }
    // Unknown/unsupported type (graph, url, folder...): shown, not actionable.
    return `<div class="sidebar-view-item is-unresolved" ${pad}>${_escapeHtml(title || String(it.type))}</div>`;
  }).join('');
}

function _renderBookmarks(body) {
  const items = state.bookmarkItems || [];
  body.innerHTML = items.length ? _bookmarkRowsHtml(items, 0) : _svEmpty('bookmarks.empty_state');
}

// ── Shared row interactions ───────────────────────────────
function _runVaultSearch(query) {
  handleAction('search-in-vault');
  const input = $('panel-search-input');
  if (!input) return;
  input.value = query;
  input.dispatchEvent(new Event('input'));
}

function _activateSidebarRow(row) {
  if (row.dataset.search) { _runVaultSearch(row.dataset.search); return; }
  const path = row.dataset.path;
  if (!path) return;
  const line = Number(row.dataset.line) || 0;
  openFileInEditor(_basename(path), path, line > 0 ? line : undefined);
}

function setupSidebarViewRowEvents() {
  document.addEventListener('click', e => {
    const row = e.target.closest('.sidebar-view .sidebar-view-item');
    if (row) _activateSidebarRow(row);
  });
  document.addEventListener('keydown', e => {
    if (e.key !== 'Enter') return;
    const row = e.target.closest && e.target.closest('.sidebar-view .sidebar-view-item');
    if (row) { e.preventDefault(); _activateSidebarRow(row); }
  });
  document.addEventListener('contextmenu', e => {
    const heading = e.target.closest('.sidebar-view .outline-item');
    if (!heading) return;
    e.preventDefault();
    e.stopPropagation();
    const link = `[[${displayName(heading.dataset.path)}#${heading.textContent}]]`;
    showContextMenu(e.clientX, e.clientY, [{
      label: I18n.t('outline.copy_link'),
      action: () => navigator.clipboard.writeText(link).catch(err => console.warn('[outline] copy failed', err)),
    }]);
  });
  document.addEventListener('contextmenu', e => {
    const row = e.target.closest('.sidebar-view [data-bookmark-path]');
    if (!row) return;
    e.preventDefault();
    e.stopPropagation();
    const path = row.dataset.bookmarkPath;
    showContextMenu(e.clientX, e.clientY, [{
      label: I18n.t('bookmarks.remove'),
      danger: true,
      action: () => toggleBookmarkForPath(path),
    }]);
  });
}

registerSidebarView({ id: 'outline', titleKey: 'panel.outline', icon: _SV_ICONS.outline, pluginId: 'outline', defaultSide: 'right', followsFile: true, render: _renderOutline });
registerSidebarView({ id: 'outgoing-links', titleKey: 'panel.outgoing_links', icon: _SV_ICONS.outgoing, pluginId: 'outgoing-links', defaultSide: 'right', followsFile: true, render: _renderOutgoing });
registerSidebarView({ id: 'tags', titleKey: 'panel.tags', icon: _SV_ICONS.tags, pluginId: 'tags-view', defaultSide: 'right', render: _renderTags });
registerSidebarView({ id: 'all-properties', titleKey: 'panel.all_properties', icon: _SV_ICONS.properties, pluginId: 'properties-view', defaultSide: 'right', render: _renderAllProperties });
registerSidebarView({ id: 'bookmarks', titleKey: 'panel.bookmarks', icon: _SV_ICONS.bookmarks, pluginId: 'bookmarks', defaultSide: 'left', render: _renderBookmarks,
  tools: [{ action: 'toggle-bookmark', titleKey: 'bookmarks.bookmark_current', icon: '<svg viewBox="0 0 24 24"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/><line x1="12" y1="8" x2="12" y2="14"/><line x1="9" y1="11" x2="15" y2="11"/></svg>' }] });
