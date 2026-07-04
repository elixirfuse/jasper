/* ═══════════════════════════════════════════════════════
   JASPER UI — filters.js
   Folder-color legend / filter popover for the graph view
   (§12 directory-based coloring).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Rebuild the popover from the live `folderColors` / `hiddenFolders`. Called
// on every open so the legend never goes stale after a vault change. One row
// per folder, in first-seen order (so the legend ordering matches the palette
// assignment order, which is what the user reads as "Folder 1 = blue, ...").
function _renderGraphFilters(state) {
  const panel = state.filtersPanel;
  if (!panel) return;
  panel.innerHTML = '';

  // Count notes per folder over the full node set (not activeNodes — hidden
  // folders still need to show their real count, or un-hiding would feel
  // arbitrary). Folders only appear if they currently have ≥1 file. Null-proto
  // (matching _computeFolderColors) so a folder literally named `__proto__` /
  // `toString` counts as a plain key instead of hitting Object.prototype and
  // rendering a garbage badge.
  const counts = Object.create(null);
  for (const n of state.nodes) counts[n.folder] = (counts[n.folder] || 0) + 1;

  // Header.
  const header = document.createElement('div');
  header.className = 'graph-filters-header';
  header.textContent = 'Color by folder';
  panel.appendChild(header);

  // One row per folder, in the same order folderColors was assigned (Object
  // insertion order for string keys is preserved by the spec, and
  // _computeFolderColors walks VAULT in first-seen order, so this matches the
  // palette assignment order deterministically).
  Object.keys(state.folderColors).forEach(folder => {
    const count = counts[folder] || 0;
    if (count === 0) return;
    const row = document.createElement('div');
    const isHidden = state.hiddenFolders.has(folder);
    row.className = 'graph-filter-row' + (isHidden ? ' off' : '');
    row.dataset.folder = folder;
    const label = _folderLabel(folder);

    const swatch = document.createElement('span');
    swatch.className = 'graph-filter-swatch';
    swatch.style.background = state.folderColors[folder];

    const name = document.createElement('span');
    name.className = 'graph-filter-name';
    name.textContent = label;

    const badge = document.createElement('span');
    badge.className = 'graph-filter-count';
    badge.textContent = String(count);

    row.appendChild(swatch);
    row.appendChild(name);
    row.appendChild(badge);

    // Toggle on click. The document click-outside listener installed by
    // toggleGraphFilters() filters through panel.contains(ev.target), so an
    // in-panel click won't dismiss the popover — no stopPropagation needed.
    row.addEventListener('click', () => {
      if (state.hiddenFolders.has(folder)) state.hiddenFolders.delete(folder);
      else state.hiddenFolders.add(folder);
      // Re-filter IN PLACE over the existing positioned nodes — no full
      // _renderGraph (which would re-randomize every node's position and reset
      // the layout). The running rAF loop reads state.activeNodes/resolvedEdges,
      // so this swap is picked up on the next frame. Gently re-heat the sim so
      // it re-settles the changed spring set without snapping positions.
      _applyGraphFilter(state);
      state.alpha = Math.max(state.alpha, 0.3);
      _refreshFilterRowStates(state);
    });
    panel.appendChild(row);
  });
}

// Flip the `.off` class on existing rows to match the current hiddenFolders
// set, without rebuilding the panel. Used after a toggle so click focus and
// scroll position survive.
function _refreshFilterRowStates(state) {
  if (!state.filtersPanel) return;
  state.filtersPanel.querySelectorAll('.graph-filter-row').forEach(row => {
    row.classList.toggle('off', state.hiddenFolders.has(row.dataset.folder));
  });
}

// Resolve the filters popover for `leafId`. Lazily creates it inside the
// leaf's `[data-role="view-graph"]` container (so multi-leaf renders find
// THIS leaf's popover, the same reason the canvas resolves through _leafEl)
// and stashes it on the leaf's state for reuse.
function _ensureFiltersPanel(leafId, state) {
  if (state.filtersPanel && state.filtersPanel.isConnected) return state.filtersPanel;
  const container = _leafEl(leafId, 'view-graph');
  if (!container) return null;
  // Prefer an existing DOM node (declared in index.html) so the markup stays
  // declarative; create one only as a fallback for callers without the
  // template (headless fixtures that build the leaf inline).
  let panel = _leafEl(leafId, 'graph-filters');
  if (!panel) {
    panel = document.createElement('div');
    panel.className = 'graph-filters hidden';
    panel.setAttribute('data-role', 'graph-filters');
    container.appendChild(panel);
  }
  state.filtersPanel = panel;
  return panel;
}

/// Toggle the folder-color legend popover for `leafId`. Called from
/// handleAction('toggle-graph-filters'). Opens (populates + shows + arms the
/// click-outside dismiss) or closes (hides + disarms). No-op if the leaf has
/// no graph state yet (the gear can only be clicked while a graph tab is
/// active, so this is purely defensive).
function toggleGraphFilters(leafId) {
  const state = _graphStateFor(leafId);
  if (!state) return;
  const panel = _ensureFiltersPanel(leafId, state);
  if (!panel) return;
  if (!panel.classList.contains('hidden')) {
    panel.classList.add('hidden');
    // Close-via-gear must disarm the dismiss listener too — otherwise it lingers
    // on document (capture) and a later reopen would stack a second one.
    _disarmFiltersDismiss(state);
    return;
  }
  _renderGraphFilters(state);
  panel.classList.remove('hidden');
  // Drop any stale armed listener before arming a fresh one (belt-and-suspenders
  // against a leaked listener from an interrupted open/close).
  _disarmFiltersDismiss(state);
  // One-shot click-outside dismissal: matches the context-menu pattern in
  // events.js. Added on the next tick so the same click that opened the panel
  // doesn't immediately close it (the toggle click bubbles to document). The
  // remover is stashed on state so close/teardown can disarm it (raw
  // addEventListener isn't on interactionCtl's AbortController).
  setTimeout(() => {
    if (panel.classList.contains('hidden')) return; // closed before this fired
    // This leaf's own graph container — used to tell THIS leaf's gear from
    // another split leaf's gear. Only this leaf's gear is "not outside"
    // (toggleGraphFilters handles that close); another leaf's gear must still
    // dismiss this popover, or a split leaves two popovers open at once.
    const myContainer = panel.closest('[data-role="view-graph"]');
    const onDocClick = (ev) => {
      // Clicks inside the panel or on THIS leaf's gear are not "outside".
      if (panel.contains(ev.target)) return;
      const gear = ev.target.closest('[data-action="toggle-graph-filters"]');
      if (gear && myContainer && myContainer.contains(gear)) return;
      panel.classList.add('hidden');
      _disarmFiltersDismiss(state);
    };
    document.addEventListener('click', onDocClick, true);
    state.filtersDismiss = () => document.removeEventListener('click', onDocClick, true);
  }, 0);
}

// Remove the armed click-outside dismiss listener, if any. Idempotent.
function _disarmFiltersDismiss(state) {
  if (state.filtersDismiss) { state.filtersDismiss(); state.filtersDismiss = null; }
}
