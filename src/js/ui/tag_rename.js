/* ═══════════════════════════════════════════════════════
   JASPER UI — tag_rename.js
   Tags view row actions (Obsidian 1.16 parity): right-click Rename… /
   Move to…, and drag a tag row onto another to nest it. Backed by the
   `rename_tag` command; a dry run supplies the confirm-dialog count.
   Kept out of sidebar_views_content.js (owned by the Tags view) so the
   view stays a pure renderer; everything here is delegated on document.
   ═══════════════════════════════════════════════════════ */

'use strict';

Object.assign(api, {
  // -> { from, to, dry_run, files, occurrences, skipped, errors, truncated }
  renameTag(from, to, { dryRun = false, skipPaths = [] } = {}) {
    return window.__TAURI__.core.invoke('rename_tag', { from, to, dryRun, skipPaths })
      .catch(err => { throw _normaliseError(err); });
  },
});

const _TAG_ROW_SEL = '#panel-tags .count-item';
let _dragTagName = null;

// Tag name (no `#`) from a Tags view row's `data-search="tag:#<tag>"`.
function _tagFromRow(row) {
  const s = (row && row.dataset && row.dataset.search) || '';
  return s.startsWith('tag:#') ? s.slice(5) : '';
}

function _normTag(s) { return String(s == null ? '' : s).trim().replace(/^#/, ''); }

// Client-side mirror of the backend `validate_tag_name` (backend is
// authoritative): letters/digits/-/_/ only, one non-digit, no empty segment.
function _isValidTagName(t) {
  return !!t && /^[\p{L}\p{N}_\-/]+$/u.test(t) && /[\p{L}_-]/u.test(t)
    && !t.split('/').some(seg => !seg);
}

// `a/b` moved under `x` -> `x/b`; an empty parent moves it to the top level.
function _tagMoveTarget(from, parent) {
  const leaf = from.slice(from.lastIndexOf('/') + 1);
  const p = _normTag(parent);
  return p ? `${p}/${leaf}` : leaf;
}

// Case-insensitive: is `cand` the tag itself or nested under it? Moving a
// tag inside its own subtree would recurse its name, so it is refused.
function _tagIsSelfOrDescendant(tag, cand) {
  const a = tag.toLowerCase(), b = cand.toLowerCase();
  return b === a || b.startsWith(a + '/');
}

// New name when dragging `drag` onto row `target`, or null when invalid/no-op.
function _tagDropTarget(drag, target) {
  if (!drag || !target || _tagIsSelfOrDescendant(drag, target)) return null;
  const to = _tagMoveTarget(drag, target);
  return to === drag ? null : to;
}

function _openFileTabs() {
  if (!state.workspace) return [];
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .filter(Boolean)
    .flatMap(leaf => (leaf.tabs || []).map(t => ({ leaf, t })))
    .filter(({ t }) => t.path);
}

// Open tabs with unsaved edits: skipped by the backend so the pending
// debounced save can't overwrite the rewrite with the stale buffer.
function _dirtyTabPaths() {
  return [...new Set(_openFileTabs().filter(({ t }) => t.dirty).map(({ t }) => t.path))];
}

function _afterTagRename(res) {
  const changed = new Set(res.files || []);
  // Our own writes are echo-suppressed, so the watcher won't refresh these.
  for (const { leaf, t } of _openFileTabs()) {
    if (changed.has(t.path) && !t.dirty && typeof _refreshCleanTabFromDisk === 'function') {
      _refreshCleanTabFromDisk(leaf, t);
    }
  }
  refreshSidebarViews('tags');
  if (typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
  showToast(I18n.t('tag_rename.done', { to: res.to, count: changed.size }));
  const problems = [];
  if (res.skipped && res.skipped.length) problems.push(I18n.t('tag_rename.skipped', { files: res.skipped.join(', ') }));
  if (res.errors && res.errors.length) problems.push(I18n.t('tag_rename.errors', { files: res.errors.map(e => e.path).join(', ') }));
  if (res.truncated) problems.push(I18n.t('tag_rename.truncated', { count: changed.size }));
  if (problems.length) showErrorDialog(problems.join('\n\n'));
}

// Dry run -> confirm with the note count -> apply -> refresh. Returns the
// apply report, or null when nothing was applied.
async function applyTagRename(fromRaw, toRaw) {
  const from = _normTag(fromRaw), to = _normTag(toRaw);
  if (!from || !to || to === from) return null;
  if (!_isValidTagName(to)) { showToast(I18n.t('tag_rename.invalid', { tag: to })); return null; }
  if (!window.__TAURI__) return null;
  try {
    const plan = await api.renameTag(from, to, { dryRun: true, skipPaths: _dirtyTabPaths() });
    const n = (plan.files || []).length;
    const skipped = plan.skipped || [];
    if (!n) {
      if (skipped.length) showErrorDialog(I18n.t('tag_rename.skipped', { files: skipped.join(', ') }));
      else showToast(I18n.t('tag_rename.none', { tag: from }));
      return null;
    }
    let msg = I18n.t('tag_rename.confirm', { from, to, count: n });
    if (skipped.length) msg += '\n\n' + I18n.t('tag_rename.confirm_skipped', { count: skipped.length });
    if (!window.confirm(msg)) return null;
    // Re-read the dirty set: the user may have typed since the dry run.
    const res = await api.renameTag(from, to, { skipPaths: _dirtyTabPaths() });
    _afterTagRename(res);
    return res;
  } catch (err) {
    showToast(I18n.t('tag_rename.failed', { error: (err && (err.message || err.code)) || String(err) }));
    return null;
  }
}

function promptRenameTag(tag) {
  const v = window.prompt(I18n.t('tag_rename.rename_prompt', { tag }), '#' + tag);
  if (v == null) return Promise.resolve(null);
  return applyTagRename(tag, v);
}

function promptMoveTag(tag) {
  const parent = window.prompt(I18n.t('tag_rename.move_prompt', { tag }), '');
  if (parent == null) return Promise.resolve(null);
  if (_normTag(parent) && _tagIsSelfOrDescendant(tag, _normTag(parent))) {
    showToast(I18n.t('tag_rename.nest_self'));
    return Promise.resolve(null);
  }
  return applyTagRename(tag, _tagMoveTarget(tag, parent));
}

function _clearTagDropMarkers() {
  document.querySelectorAll('.tag-drop-target').forEach(r => r.classList.remove('tag-drop-target'));
}

function setupTagRenameEvents() {
  document.addEventListener('contextmenu', e => {
    const row = e.target.closest && e.target.closest(_TAG_ROW_SEL);
    const tag = _tagFromRow(row);
    if (!tag) return;
    e.preventDefault();
    e.stopPropagation();
    showContextMenu(e.clientX, e.clientY, [
      { label: _escapeHtml(I18n.t('tag_rename.rename')), action: () => promptRenameTag(tag) },
      { label: _escapeHtml(I18n.t('tag_rename.move')), action: () => promptMoveTag(tag) },
    ]);
  });
  document.addEventListener('dragstart', e => {
    const tag = _tagFromRow(e.target.closest && e.target.closest(_TAG_ROW_SEL));
    if (!tag) return;
    _dragTagName = tag;
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData('text/plain', '#' + tag);
  });
  document.addEventListener('dragover', e => {
    if (!_dragTagName) return;
    const row = e.target.closest && e.target.closest(_TAG_ROW_SEL);
    _clearTagDropMarkers();
    if (!row || !_tagDropTarget(_dragTagName, _tagFromRow(row))) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    row.classList.add('tag-drop-target');
  });
  document.addEventListener('drop', e => {
    if (!_dragTagName) return;
    const drag = _dragTagName;
    _dragTagName = null;
    _clearTagDropMarkers();
    const row = e.target.closest && e.target.closest(_TAG_ROW_SEL);
    const to = row && _tagDropTarget(drag, _tagFromRow(row));
    if (!to) return;
    e.preventDefault();
    applyTagRename(drag, to);
  });
  document.addEventListener('dragend', () => { _dragTagName = null; _clearTagDropMarkers(); });
}

setupTagRenameEvents();
