/* ═══════════════════════════════════════════════════════
   JASPER UI — bases_groups.js
   Per-leaf group state for grouped .base views (table / cards / list /
   kanban): collapse, order, hidden, and session-added (empty) groups, plus
   the toolbar "Groups" menu that edits them.

   SESSION-ONLY by design: .base files are never written back (the hand-rolled
   YAML parser has no serializer and there is no .base save path), so group
   order/hidden/added cannot round-trip into the file safely. State is keyed
   by leafId (split panes may show two bases at once) and resets when the leaf
   switches to a different .base file or view.
   ═══════════════════════════════════════════════════════ */

'use strict';

// leafId -> { path, viewName, tab, result, collapsed:Set, hidden:Set,
//             order:string[], added:string[], drag }
const _baseLeafState = new Map();

function _baseStateFor(leafId, path, viewName) {
  let st = _baseLeafState.get(leafId);
  if (!st || st.path !== path || st.viewName !== viewName) {
    st = {
      path, viewName, tab: null, result: null,
      collapsed: new Set(), hidden: new Set(), order: [], added: [], drag: null,
    };
    _baseLeafState.set(leafId, st);
  }
  return st;
}

// Stable identity for a group. Backend grouping is case-insensitive, so the
// id is too. Real values are `v:`-prefixed so the "no value" bucket's id can
// never collide with one (ids also land in data-group-id attributes, so no
// control-char sentinels).
function _baseGroupId(group) {
  return group.missing ? 'missing' : 'v:' + String(group.key).toLowerCase();
}

function _baseGroupLabel(group, groupBy) {
  if (group.missing) return I18n.t('bases.group_none');
  if (group.key === '' && groupBy === 'file.folder') return '/';
  return String(group.key);
}

// Every group (hidden ones included) in display order. Kanban boards also get
// the session-added empty columns so a card can be dropped into a new value.
function _baseOrderedGroups(st, groups, viewType) {
  const all = groups.slice();
  if (viewType === 'kanban') {
    const have = new Set(all.map(_baseGroupId));
    st.added.forEach(key => {
      const g = { key, rows: [], added: true };
      const id = _baseGroupId(g);
      if (!have.has(id)) { all.push(g); have.add(id); }
    });
  }
  if (!st.order.length) return all;
  const rank = g => { const i = st.order.indexOf(_baseGroupId(g)); return i < 0 ? Infinity : i; };
  return all
    .map((g, i) => ({ g, i }))
    .sort((a, b) => (rank(a.g) - rank(b.g)) || (a.i - b.i))
    .map(x => x.g);
}

// Groups to render for `leafId`. Falls back to the backend order when the
// leaf has no state yet (e.g. _renderBaseResult called directly).
function _baseVisibleGroups(leafId, groups, viewType) {
  const st = _baseLeafState.get(leafId);
  if (!st) return groups;
  return _baseOrderedGroups(st, groups, viewType).filter(g => !st.hidden.has(_baseGroupId(g)));
}

// Re-render from the cached query result (no backend round-trip).
function _baseRerender(leafId) {
  const st = _baseLeafState.get(leafId);
  if (!st || !st.result) return;
  const container = _leafEl(leafId, 'base-table-container');
  const empty = _leafEl(leafId, 'base-empty');
  if (container && empty) _renderBaseResult(container, empty, st.result, leafId);
}

// Collapse/expand toggle for a group section or Kanban column. Toggles the
// `collapsed` class in place (no re-render) and remembers it per leaf.
function _baseCollapseToggle(leafId, group, sectionEl) {
  const st = _baseLeafState.get(leafId);
  const id = _baseGroupId(group);
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'base-group-toggle';
  const sync = () => {
    const c = !!st && st.collapsed.has(id);
    sectionEl.classList.toggle('collapsed', c);
    btn.setAttribute('aria-expanded', String(!c));
    btn.title = I18n.t(c ? 'bases.group_expand' : 'bases.group_collapse');
    btn.setAttribute('aria-label', btn.title);
    btn.textContent = c ? '▸' : '▾';
  };
  btn.addEventListener('click', (e) => {
    e.stopPropagation();
    if (!st) return;
    if (st.collapsed.has(id)) st.collapsed.delete(id); else st.collapsed.add(id);
    sync();
  });
  sync();
  return btn;
}

function _baseGroupMenuButton(leafId) {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'settings-btn base-group-menu-btn';
  btn.setAttribute('aria-haspopup', 'dialog');
  btn.textContent = I18n.t('bases.groups');
  btn.addEventListener('click', (e) => { e.stopPropagation(); _baseOpenGroupMenu(btn, leafId); });
  return btn;
}

function _baseMenuIconBtn(text, labelKey, disabled, onClick) {
  const b = document.createElement('button');
  b.type = 'button';
  b.textContent = text;
  b.title = I18n.t(labelKey);
  b.setAttribute('aria-label', b.title);
  b.disabled = disabled;
  b.addEventListener('click', onClick);
  return b;
}

// Group menu: show/hide each group, move it up/down, and (Kanban with a
// writable groupBy) add an empty column. Every change re-renders the view
// behind the menu from the cached result.
function _baseOpenGroupMenu(anchor, leafId) {
  document.querySelectorAll('.base-group-menu').forEach(m => m.remove());
  const st = _baseLeafState.get(leafId);
  if (!st || !st.result) return;
  const result = st.result;
  const viewType = result.view_type || 'table';

  const menu = document.createElement('div');
  menu.className = 'base-group-menu';
  menu.setAttribute('role', 'dialog');
  menu.setAttribute('aria-label', I18n.t('bases.groups'));
  menu.style.position = 'absolute';
  const rect = anchor.getBoundingClientRect();
  menu.style.top = (rect.bottom + 4) + 'px';
  menu.style.left = rect.left + 'px';
  const list = document.createElement('div');
  list.className = 'base-group-menu-list';
  menu.appendChild(list);

  const fill = () => {
    list.innerHTML = '';
    const ordered = _baseOrderedGroups(st, result.groups || [], viewType);
    const ids = ordered.map(_baseGroupId);
    const move = (idx, dir) => {
      const j = idx + dir;
      if (j < 0 || j >= ids.length) return;
      [ids[idx], ids[j]] = [ids[j], ids[idx]];
      st.order = ids;
      update();
    };
    ordered.forEach((g, idx) => {
      const id = ids[idx];
      const row = document.createElement('div');
      row.className = 'base-group-menu-item';
      row.dataset.groupId = id;
      const cb = document.createElement('input');
      cb.type = 'checkbox';
      cb.checked = !st.hidden.has(id);
      cb.setAttribute('aria-label', I18n.t('bases.group_visible'));
      cb.addEventListener('change', () => {
        if (cb.checked) st.hidden.delete(id); else st.hidden.add(id);
        update();
      });
      const label = document.createElement('span');
      label.className = 'base-group-menu-label';
      label.textContent = _baseGroupLabel(g, result.group_by);
      row.append(
        cb, label,
        _baseMenuIconBtn('↑', 'bases.group_move_up', idx === 0, () => move(idx, -1)),
        _baseMenuIconBtn('↓', 'bases.group_move_down', idx === ordered.length - 1, () => move(idx, 1)),
      );
      list.appendChild(row);
    });
  };
  const update = () => { fill(); _baseRerender(leafId); };
  fill();

  if (viewType === 'kanban' && _baseKanbanWritable(result.group_by)) {
    const form = document.createElement('form');
    form.className = 'base-group-add';
    const input = document.createElement('input');
    input.type = 'text';
    input.className = 'base-group-add-input';
    input.placeholder = I18n.t('bases.group_add_placeholder');
    const add = document.createElement('button');
    add.type = 'submit';
    add.className = 'settings-btn';
    add.textContent = I18n.t('bases.group_add');
    form.append(input, add);
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      // Control chars would be rejected by the backend write anyway; drop
      // them here so the column label matches what a drop would write.
      const name = input.value.replace(/[\u0000-\u001f\u007f]/g, '').trim();
      if (!name) return;
      const id = _baseGroupId({ key: name });
      const exists = (result.groups || []).some(g => _baseGroupId(g) === id)
        || st.added.some(k => _baseGroupId({ key: k }) === id);
      if (!exists) st.added.push(name);
      st.hidden.delete(id);
      input.value = '';
      update();
    });
    menu.appendChild(form);
  }

  document.body.appendChild(menu);
  const close = (e) => {
    // composedPath, not menu.contains(target): a move/visibility click
    // re-fills the list and detaches its own button before this bubbles here.
    if (e.type === 'keydown' ? e.key !== 'Escape' : e.composedPath().includes(menu)) return;
    menu.remove();
    document.removeEventListener('click', close);
    document.removeEventListener('keydown', close);
  };
  setTimeout(() => {
    document.addEventListener('click', close);
    document.addEventListener('keydown', close);
  }, 0);
}
