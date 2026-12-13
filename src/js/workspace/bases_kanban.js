/* ═══════════════════════════════════════════════════════
   JASPER UI — bases_kanban.js
   Kanban layout for a `.base` view with `type: kanban`: one column per
   group (from `groupBy`), one card per row. Dragging a card to another
   column writes that column's value into the note:
     - `file.folder` grouping  -> move the file (rename_entry, rewrites links)
     - `formula.*` / other `file.*` -> read-only (derived, nothing to write)
     - anything else            -> set the frontmatter property
       (set_frontmatter_property; `note.x` writes key `x`)
   Column order/visibility/collapse come from bases_groups.js (per leaf).
   ═══════════════════════════════════════════════════════ */

'use strict';

function _baseKanbanWritable(groupBy) {
  if (!groupBy) return false;
  if (groupBy === 'file.folder') return true;
  return !groupBy.startsWith('file.') && !groupBy.startsWith('formula.');
}

function _baseToast(msg) {
  if (typeof showToast === 'function') showToast(msg);
  else console.warn(msg);
}

// Every open tab (any leaf) backed by `path`.
function _baseOpenTabsFor(path) {
  if (typeof getAllLeafIds !== 'function' || typeof state === 'undefined' || !state.workspace) return [];
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .filter(Boolean)
    .flatMap(leaf => (leaf.tabs || []).map(t => ({ leaf, t })))
    .filter(({ t }) => t.path === path);
}

function _renderKanban(container, columns, groups, leafId, groupBy) {
  const st = _baseLeafState.get(leafId);
  const writable = !!st && _baseKanbanWritable(groupBy);
  const board = document.createElement('div');
  board.className = 'base-kanban';

  groups.forEach(group => {
    const id = _baseGroupId(group);
    const col = document.createElement('section');
    col.className = 'base-kanban-column';
    col.dataset.groupId = id;
    const label = _baseGroupLabel(group, groupBy);
    col.setAttribute('aria-label', label);

    const header = document.createElement('div');
    header.className = 'base-kanban-header';
    const title = document.createElement('span');
    title.className = 'base-kanban-title';
    title.textContent = label;
    const count = document.createElement('span');
    count.className = 'base-kanban-count';
    count.textContent = String(group.rows.length);
    header.append(_baseCollapseToggle(leafId, group, col), title, count);
    col.appendChild(header);

    const cards = document.createElement('div');
    cards.className = 'base-kanban-cards';
    group.rows.forEach(row => {
      const card = _makeBaseCard(columns, row);
      if (writable) {
        card.draggable = true;
        card.addEventListener('dragstart', (e) => {
          st.drag = { path: row.path, fromId: id };
          if (e.dataTransfer) {
            e.dataTransfer.effectAllowed = 'move';
            e.dataTransfer.setData('text/plain', row.path);
          }
          card.classList.add('dragging');
        });
        card.addEventListener('dragend', () => {
          st.drag = null;
          card.classList.remove('dragging');
        });
      }
      cards.appendChild(card);
    });
    col.appendChild(cards);

    if (writable) {
      // Only accept a drag that started in THIS leaf's board (st.drag is
      // per leaf), so a drag from another pane is never misapplied here.
      col.addEventListener('dragover', (e) => {
        if (!st.drag) return;
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
        col.classList.add('drop-target');
      });
      col.addEventListener('dragleave', (e) => {
        if (!col.contains(e.relatedTarget)) col.classList.remove('drop-target');
      });
      col.addEventListener('drop', (e) => {
        col.classList.remove('drop-target');
        const drag = st.drag;
        if (!drag) return;
        e.preventDefault();
        st.drag = null;
        if (drag.fromId === id) return;
        _baseKanbanMoveCard(leafId, drag.path, group);
      });
    }
    board.appendChild(col);
  });
  container.appendChild(board);
}

// Write `group`'s value into the note at `path` (or move it, for
// file.folder), then re-query the base. Refuses when the note has unsaved
// edits in an open tab: writing underneath would be clobbered by the next
// save. Returns true when a write was made.
async function _baseKanbanMoveCard(leafId, path, group) {
  const st = _baseLeafState.get(leafId);
  const groupBy = st && st.result && st.result.group_by;
  if (!_baseKanbanWritable(groupBy)) return false;
  const open = _baseOpenTabsFor(path);
  if (open.some(({ t }) => t.dirty)) {
    _baseToast(I18n.t('bases.kanban_unsaved'));
    return false;
  }
  try {
    if (groupBy === 'file.folder') {
      const name = path.split('/').pop();
      const folder = group.missing ? '' : String(group.key);
      const to = folder ? folder + '/' + name : name;
      if (to === path) return false;
      if (group.added && folder) {
        try { await api.createFolder(folder); } catch (e) {
          if (!e || e.code !== 'AlreadyExists') throw e;
        }
      }
      const res = typeof _renameWithOpenTabs === 'function'
        ? await _renameWithOpenTabs(path, to, () => api.renameEntry(path, to, true))
        : await api.renameEntry(path, to, true);
      const newRel = (res && res.new_rel) || to;
      open.forEach(({ t }) => { t.path = newRel; });
      if (res && res.link_rewrite_error) {
        _baseToast(I18n.t('bases.kanban_link_error', { message: res.link_rewrite_error }));
      }
      if (typeof reloadVaultTree === 'function') await reloadVaultTree();
      if (open.length) {
        if (typeof renderTabs === 'function') {
          new Set(open.map(({ leaf }) => leaf.id)).forEach(id => renderTabs(id));
        }
        if (typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
      }
    } else {
      const key = groupBy.startsWith('note.') ? groupBy.slice(5) : groupBy;
      await api.setFrontmatterProperty(path, key, group.missing ? null : String(group.key));
      // The backend suppresses the watcher echo of its own write, so clean
      // open tabs of this note must be refreshed here.
      if (typeof _refreshCleanTabFromDisk === 'function') {
        open.forEach(({ leaf, t }) => _refreshCleanTabFromDisk(leaf, t));
      }
    }
  } catch (err) {
    _baseToast(I18n.t('bases.kanban_move_failed', {
      message: (err && (err.message || err.code)) || String(err),
    }));
    return false;
  }
  if (st.tab) _loadBaseTab(leafId, st.tab);
  return true;
}
