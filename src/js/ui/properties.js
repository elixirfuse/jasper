/* ═══════════════════════════════════════════════════════
   JASPER UI — properties.js
   Metadata cache properties panel and backlinks views.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Monotonic guard against stale async responses. Rapid tab/file switches fire
// overlapping getBacklinks/getFileMetadata calls; without a guard a slow
// response for an old file can resolve LAST and overwrite the panel with the
// wrong file's data. Each call bumps a per-guard counter and returns a check()
// that's true only if no newer call has started since. One guard instance per
// distinct async render (count, backlinks list, properties).
function _seqGuard() {
  let n = 0;
  return () => { const mine = ++n; return () => mine === n; };
}
const _backlinkCountSeq = _seqGuard();
const _backlinksListSeq = _seqGuard();
// One guard per pane. A shared one let a render in one pane cancel another
// pane's pending answer, leaving that pane on its previous note's rows.
const _propertiesSeqs = new Map();
function _propertiesSeq(leafId) {
  if (!_propertiesSeqs.has(leafId)) _propertiesSeqs.set(leafId, _seqGuard());
  return _propertiesSeqs.get(leafId)();
}

// ── Draft-overlay push (metadata cache, EH-0012) ────────────
// Walks every leaf (all panes, not just the focused one — a split can have
// note A's unsaved edit live in one pane while note B's backlinks panel is
// open in another) and pushes each dirty, vault-backed tab's live CM6 buffer
// into the backend's overlay_draft_links cache before any backlinks read.
// This is fire-and-forget from the caller's perspective (errors — e.g. no
// editor handle yet, IPC hiccup — are swallowed so a stale/missing overlay
// never blocks the backlinks fetch that follows); it only ever ADDS
// freshness, never removes it, so a failed push just falls back to the
// last-known-good overlay or on-disk truth. No-op outside Tauri.
function _pushDirtyDraftOverlays() {
  if (!window.__TAURI__) return Promise.resolve();
  // Clear ALL prior draft overlays FIRST, then re-push only the still-dirty
  // tabs below. Overlays live in the SHARED backend cache; nothing evicts them
  // when a draft is discarded/closed without saving, so a never-saved note's
  // phantom [[wikilinks]] would poison backlinks + graph edges for the rest of
  // the session (Finding 5). Clear-then-reapply evicts them: a tab that is no
  // longer dirty simply isn't re-pushed, so its overlay stays gone. (Called via
  // raw invoke rather than an api_io wrapper to keep the change inside this
  // owned file; an api.clearDraftOverlays() wrapper would be equivalent.)
  return window.__TAURI__.core.invoke('clear_draft_overlays')
    .catch(() => {})
    .then(() => {
      const leafIds = getAllLeafIds(state.workspace.root);
      const pushes = [];
      for (const leafId of leafIds) {
        const leaf = findNodeById(state.workspace.root, leafId);
        const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
        if (!tab || !tab.dirty || tab.path == null) continue;
        const handle = getEditorHandle(leafId);
        if (!handle || typeof handle.getDoc !== 'function') continue;
        pushes.push(api.overlayDraftLinks(tab.path, handle.getDoc()).catch(() => {}));
      }
      return Promise.all(pushes);
    });
}

// ── Backlink count (metadata cache, EH-0019) ───────────────
// Live backlink count for the active vault-backed file. Falls back to "0" and
// is hidden entirely for pathless/special tabs. Outside the Tauri runtime
// (headless tests) the count stays at its last value silently.
function updateBacklinkCount() {
  _syncPropertyCount();
  const el = $('backlink-count');
  if (!el) return;
  const tab = _activeTab();
  // Only real vault files have backlinks; graph/canvas/empty/pathless tabs show none.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    el.textContent = I18n.t('status.backlinks', { count: 0 });
    return;
  }
  if (!window.__TAURI__) return; // headless: leave default
  const isCurrent = _backlinkCountSeq();
  // Count-only: skip the backend's per-source snippet file reads.
  _pushDirtyDraftOverlays()
    .then(() => api.getBacklinks(tab.path, false))
    .then(hits => {
      if (!isCurrent()) return; // superseded by a newer file switch
      const n = Array.isArray(hits) ? hits.length : 0;
      el.textContent = I18n.t('status.backlinks', { count: n });
    })
    .catch(() => { /* transient; leave the previous count */ });
}

// ── Backlinks list (metadata cache, EH-0019 → right-sidedock) ──
// Singular global — populates #backlinks-list inside #right-panel with the
// active (focused) leaf's backlinks. Mirrors updateBacklinkCount()'s gating
// exactly (same active-tab resolution, same special-tab guards, same headless
// no-op) so the two stay in lockstep: the count in the footer and the list in
// the right dock always describe the same file. Each row carries data-path
// (source_path) + data-line (line_no) for the click-to-open delegation in
// events.js. Refreshes silently when the panel is collapsed — CSS just hides
// the DOM update, so opening the panel later is instant.
// Monotonic request token: rapid file switches fire overlapping getBacklinks
// calls, and without this a slow response for an old file could resolve LAST
// and overwrite the list (whose rows are clickable) with the wrong file's
// backlinks. Each render bumps the token; a resolving promise is dropped unless
// it's still the latest.
function renderBacklinksPanel() {
  const list = $('backlinks-list');
  if (!list) return;
  const tab = _activeTab();
  const isCurrent = _backlinksListSeq();
  // Same guard as updateBacklinkCount: no backlinks for non-vault/special tabs.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    list.innerHTML = `<div class="empty-state" data-i18n-text="backlinks.open_note_prompt">${I18n.t('backlinks.open_note_prompt')}</div>`;
    return;
  }
  if (!window.__TAURI__) return; // headless: leave default
  _pushDirtyDraftOverlays()
    .then(() => api.getBacklinks(tab.path))
    .then(hits => {
      if (!isCurrent()) return; // superseded by a newer render
      if (!Array.isArray(hits) || hits.length === 0) {
        list.innerHTML = `<div class="empty-state" data-i18n-text="backlinks.no_backlinks">${I18n.t('backlinks.no_backlinks')}</div>`;
      } else {
        list.innerHTML = hits.map(h => _backlinkRow(h.source_path, h)).join('');
      }
      _appendUnlinkedMentions(list, tab.path, isCurrent);
    })
    .catch(() => { /* transient; leave the previous list */ });
}

function _backlinkRow(path, h) {
  const snippet = _escapeHtml(h.snippet || '');
  return `<div class="backlink-item" data-path="${_escapeHtml(path)}" data-line="${Number(h.line_no) || 0}">` +
    `<div class="backlink-file">${_escapeHtml(_basename(path))}</div>` +
    (snippet ? `<div class="backlink-snippet">${snippet}</div>` : '') +
    `</div>`;
}

// Loaded after the linked hits: this one reads every note in the vault.
function _appendUnlinkedMentions(list, rel, isCurrent) {
  if (typeof api.getUnlinkedMentions !== 'function') return;
  if (state.vaultConfig?.backlinks_unlinked === false) return;
  api.getUnlinkedMentions(rel).then(hits => {
    if (!isCurrent() || !Array.isArray(hits) || hits.length === 0) return;
    list.insertAdjacentHTML('beforeend',
      `<div class="panel-title unlinked-title" data-i18n-text="backlinks.unlinked">${I18n.t('backlinks.unlinked')}</div>` +
      hits.map(h => _backlinkRow(h.rel_path, h)).join(''));
  }).catch(() => {});
}

// Filename helper: basename without extension. 'notes/foo.md' → 'foo'.
// Used to derive a backlink row's display name from its source_path.
function _basename(path) {
  if (!path) return '';
  const slash = path.lastIndexOf('/');
  const file = slash >= 0 ? path.slice(slash + 1) : path;
  const dot = file.lastIndexOf('.');
  return dot > 0 ? file.slice(0, dot) : file;
}

// ── Properties panel (metadata cache, EH-0019) ─────────────
// Renders `leafId`'s (default: the focused leaf's) own active tab's
// frontmatter (key/value rows) and tag chips into that leaf's own
// .properties-panel, read from the metadata cache via api.getFileMetadata().
// Per-leaf (not a singular global): each pane can show a different file, so
// each pane's panel reflects that leaf's own active tab. Hidden entirely for
// non-vault / special / empty tabs and in headless tests.
function renderPropertiesPanel(leafId) {
  leafId = leafId || _activeLeaf().id;
  const panel = _leafEl(leafId, 'properties-panel');
  if (!panel) return;
  // Taken before the early returns: a tab with no panel must also cancel the
  // previous note's pending answer, or it lands after the panel was cleared.
  const isCurrent = _propertiesSeq(leafId);
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  // Only real vault files carry metadata.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    _clearPropertiesPanel(panel);
    return;
  }
  // Settings > Editor > Properties in document: 'hidden' hides the panel;
  // 'source' also hides it, since the editor already shows the raw YAML
  // (there is no live-preview frontmatter widget to switch to source).
  const display = state.vaultConfig && state.vaultConfig.properties_display;
  if (display === 'hidden' || display === 'source') {
    _clearPropertiesPanel(panel);
    return;
  }
  if (!window.__TAURI__) { panel.classList.add('hidden'); return; } // headless
  // types.json (property -> widget type) decides which rows get the date
  // picker. A missing/failed registry just means plain text rows.
  const types = typeof api.getTypesConfig === 'function'
    ? api.getTypesConfig().catch(() => ({}))
    : Promise.resolve({});
  Promise.all([api.getFileMetadata(tab.path), types])
    .then(([meta, typeMap]) => {
      if (!isCurrent()) return; // superseded by a newer file switch on this leaf
      _fillPropertiesPanel(panel, meta || {}, { types: typeMap || {}, path: tab.path });
    })
    .catch(() => {
      // A failed refresh of the note on screen is transient: keep its rows.
      // Rows left over from another note are wrong, and editable: drop them.
      if (isCurrent() && panel.dataset.path !== tab.path) _clearPropertiesPanel(panel);
    });
}

function _clearPropertiesPanel(panel) {
  panel.classList.add('hidden');
  panel.innerHTML = '';
  delete panel.dataset.path;
  _syncPropertyCount();
}

// Status bar "N properties" (Obsidian): the active leaf's panel row count,
// hidden when that note has none. Called after every panel render and on
// active-file changes (updateBacklinkCount), so it follows the focused pane.
function _syncPropertyCount() {
  const el = $('property-count');
  if (!el) return;
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  const panel = leaf && typeof _leafEl === 'function' ? _leafEl(leaf.id, 'properties-panel') : null;
  const n = panel && !panel.classList.contains('hidden') ? panel.querySelectorAll('.property-row').length : 0;
  el.classList.toggle('hidden', n === 0);
  el.textContent = n ? I18n.t('status.properties', { count: n }) : '';
}

// Obsidian's property type icons (Lucide names). `multitext` is the
// types.json name for a list.
const _PROPERTY_TYPE_ICONS = {
  text: 'text', list: 'list', multitext: 'list', number: 'binary', checkbox: 'square-check',
  date: 'calendar', datetime: 'clock', tags: 'tags', aliases: 'forward', cssclasses: 'paintbrush',
};

// types.json is vault input: only accept the table's own keys.
const _isPropertyType = (t) => Object.prototype.hasOwnProperty.call(_PROPERTY_TYPE_ICONS, t);

// A key's type: Obsidian's reserved keys first, then types.json, then what the
// backend inferred from the YAML (meta.frontmatter_kinds), else text.
function _propertyType(key, types, kinds) {
  const k = String(key).toLowerCase();
  if (k === 'tags' || k === 'aliases' || k === 'cssclasses') return k;
  for (const [name, type] of Object.entries(types || {})) {
    if (name.toLowerCase() === k && _isPropertyType(String(type).toLowerCase())) return String(type).toLowerCase();
  }
  const inferred = kinds && kinds[key];
  return _isPropertyType(inferred) ? inferred : 'text';
}

// SVG for a type icon, from the vendored Lucide set (fixed names from the
// table above, never note text).
function _propertyIconSvg(type) {
  const name = _isPropertyType(type) ? _PROPERTY_TYPE_ICONS[type] : 'text';
  const lucide = window.__jasperLucideIcons;
  const inner = lucide && typeof lucide[name] === 'string' ? lucide[name] : '';
  return `<span class="property-icon metadata-property-icon" data-property-type="${type}" aria-hidden="true">` +
    (inner ? `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="svg-icon lucide-${name}">${inner}</svg>` : '') +
    '</span>';
}

// Re-render every pane's properties panel (properties_display changed).
function renderAllPropertiesPanels() {
  document.querySelectorAll('.workspace-leaf[data-leaf-id]').forEach((el) => {
    renderPropertiesPanel(el.dataset.leafId);
  });
}

// Build the properties-panel DOM from a FileMetadataView.
// Exposed (no underscore) so the headless test can call it directly with a
// fixture object, independent of the Tauri bridge.
// `opts` = { types: types.json map, path: vault-relative note path }; both
// optional (without them every row is plain text, the pre-picker behavior).
// Obsidian's layout: a "Properties" heading, then one row per frontmatter key
// in file order, the `tags` list as chips. Only frontmatter belongs here:
// `#tags` written in the note body are not properties (meta.tags mixes both).
function _fillPropertiesPanel(panel, meta, opts) {
  const fm = meta.frontmatter || null;
  const types = (opts && opts.types) || {};
  const hasFrontmatter = fm && Object.keys(fm).length > 0;
  if (!hasFrontmatter) {
    _clearPropertiesPanel(panel);
    return;
  }
  panel.classList.remove('hidden');

  // File order from the backend (the frontmatter map itself is unordered);
  // keys it does not list still render, after the ordered ones.
  const ordered = Array.isArray(meta.frontmatter_keys)
    ? meta.frontmatter_keys.filter(k => Object.prototype.hasOwnProperty.call(fm, k))
    : [];
  const keys = ordered.concat(Object.keys(fm).filter(k => !ordered.includes(k)));

  const kinds = meta.frontmatter_kinds || {};
  const parts = [];
  parts.push(`<div class="properties-heading">${_escapeHtml(I18n.t('properties.heading'))}</div>`);
  parts.push('<div class="properties-rows metadata-content">');
  for (const key of keys) {
    const value = fm[key];
    // Values are plain strings from the cache; escape before injecting.
    const k = _escapeHtml(key);
    const keyCell = `<span class="property-key metadata-property-key">${_propertyIconSvg(_propertyType(key, types, kinds))}${k}</span>`;
    const kind = _propertyDateKind(types, key);
    if (kind) {
      const raw = value == null ? '' : String(value);
      const shown = raw ? dtDisplay(raw, kind) : I18n.t('date_picker.empty');
      parts.push(
        `<div class="property-row metadata-property">${keyCell}` +
        `<button type="button" class="property-value metadata-property-value property-date${raw ? '' : ' is-empty'}" ` +
        `data-prop-key="${k}" data-prop-kind="${kind}" data-prop-value="${_escapeHtml(raw)}" ` +
        `aria-haspopup="dialog">${_escapeHtml(shown)}</button></div>`,
      );
      continue;
    }
    if (String(key).toLowerCase() === 'tags') {
      // The cache joins list values with ", ". Shown without '#', as Obsidian.
      const chips = String(value == null ? '' : value).split(',')
        .map(t => t.trim().replace(/^#/, ''))
        .filter(Boolean)
        .map(t => `<span class="property-tag tag">${_escapeHtml(t)}</span>`)
        .join('');
      parts.push(
        `<div class="property-row metadata-property">${keyCell}` +
        `<span class="property-value metadata-property-value property-tags">${chips}</span></div>`,
      );
      continue;
    }
    const v = _escapeHtml(String(value));
    parts.push(
      `<div class="property-row metadata-property">${keyCell}` +
      `<span class="property-value metadata-property-value">${v}</span></div>`,
    );
  }
  parts.push('</div>');
  panel.innerHTML = parts.join('');
  // Set together with the rows, so the path a commit writes to always names
  // the note whose rows are showing.
  if (opts && opts.path != null) panel.dataset.path = opts.path;
  _bindPropertyDatePicker(panel);
  _syncPropertyCount();
}

// types.json lookup, case-insensitive like Obsidian. Returns 'date',
// 'datetime', or null.
function _propertyDateKind(types, key) {
  const want = String(key).toLowerCase();
  for (const [name, type] of Object.entries(types || {})) {
    if (name.toLowerCase() !== want) continue;
    const t = String(type).toLowerCase();
    return t === 'date' || t === 'datetime' ? t : null;
  }
  return null;
}

// One delegated click handler per panel (innerHTML re-renders keep it).
// Commits write ISO back via set_frontmatter_property; the button updates
// optimistically and the watcher/reindex refreshes the cache.
function _bindPropertyDatePicker(panel) {
  if (panel._datePickerBound) return;
  panel._datePickerBound = true;
  panel.addEventListener('click', (e) => {
    const btn = e.target.closest('.property-date');
    if (!btn || !panel.contains(btn)) return;
    const { propKey: key, propKind: kind, propValue: value } = btn.dataset;
    // Read when the picker opens, not at commit: the panel can move to another
    // note while the picker is up, and this key belongs to the note clicked.
    const path = panel.dataset.path;
    openDatePicker({
      anchor: btn, value, kind,
      onCommit: (iso) => {
        if (path == null) return;
        const show = (v) => {
          btn.dataset.propValue = v;
          btn.textContent = v ? dtDisplay(v, kind) : I18n.t('date_picker.empty');
          btn.classList.toggle('is-empty', !v);
        };
        show(iso);
        _commitPropertyDate(path, key, iso).then(ok => { if (!ok) show(value); });
      },
    });
  });
}

// set_frontmatter_property rewrites the file underneath any open tab of this
// note and suppresses its own watcher echo, so nothing refreshes the editor
// buffer: the next autosave would write the OLD frontmatter back over the new
// value. Save unsaved edits first, then reload the (now clean) tabs from disk,
// as the kanban view does. Resolves false when nothing was written.
async function _commitPropertyDate(path, key, iso) {
  // Defined in bases_kanban.js / editor_ui.js / listeners.js (load later).
  const open = typeof _baseOpenTabsFor === 'function' ? _baseOpenTabsFor(path) : [];
  for (const { leaf, t } of open) {
    if (t.dirty && typeof saveActiveTab === 'function') await saveActiveTab(t.id, leaf.id);
  }
  // A failed save already toasted; writing underneath would be overwritten.
  if (open.some(({ t }) => t.dirty)) return false;
  try {
    await api.setFrontmatterProperty(path, key, iso);
  } catch (err) {
    if (typeof showToast === 'function') showToast(err && err.message ? err.message : String(err));
    return false;
  }
  if (typeof _refreshCleanTabFromDisk === 'function') {
    open.forEach(({ leaf, t }) => _refreshCleanTabFromDisk(leaf, t));
  }
  return true;
}

// _escapeHtml is defined once in file_tree.js (loads before this file).
