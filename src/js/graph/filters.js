/* ═══════════════════════════════════════════════════════
   JASPER UI — filters.js
   Folder/tag color legend + filter popover for the graph view
   (§12 directory-based coloring + tag coloring).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Rebuild the popover from the live color maps + hidden sets under the active
// mode. Called on every open (and on a mode switch) so the legend never goes
// stale after a vault change. Renders a Color-by toggle header (Folder / Tag),
// then one row per bucket in first-seen order, so the legend ordering matches
// the palette assignment order the user reads as "bucket 1 = blue, ...".
function _renderGraphFilters(state) {
  const panel = state.filtersPanel;
  if (!panel) return;
  panel.innerHTML = '';

  // ── Mode toggle header ──
  // Two pill buttons; the active one carries .active (styled via --accent in
  // components.css) + aria-pressed for a11y. Clicking switches the mode, which
  // re-colors every node (via _nodeColor reading colorMode) AND re-filters
  // (active set switches to the new mode's hidden buckets) — all in place over
  // the settled positions, no full _renderGraph.
  const modeRow = document.createElement('div');
  modeRow.className = 'graph-filters-mode';
  const folderBtn = _modeButton(I18n.t('graph.mode_folder'), state.colorMode === 'folder');
  const tagBtn = _modeButton(I18n.t('graph.mode_tag'), state.colorMode === 'tag');
  modeRow.appendChild(folderBtn);
  modeRow.appendChild(tagBtn);
  panel.appendChild(modeRow);

  folderBtn.addEventListener('click', () => _setColorMode(state, 'folder'));
  tagBtn.addEventListener('click', () => _setColorMode(state, 'tag'));

  if (state.center) {
    const row = document.createElement('label');
    row.className = 'graph-filters-depth';
    const name = document.createElement('span');
    name.textContent = `${I18n.t('graph.depth')}: ${state.depth}`;
    const range = document.createElement('input');
    range.type = 'range';
    range.min = '1';
    range.max = '5';
    range.value = String(state.depth);
    range.addEventListener('input', () => {
      state.depth = Number(range.value);
      name.textContent = `${I18n.t('graph.depth')}: ${state.depth}`;
      _applyGraphFilter(state);
      state.alpha = Math.max(state.alpha, 0.3);
      _kickGraph(state);
    });
    row.append(name, range);
    panel.appendChild(row);
  }

  _appendGroupRows(panel, state);

  // ── Bucket rows for the active mode ──
  // Count notes per bucket over the FULL node set (not activeNodes — hidden
  // buckets still need to show their real count, or un-hiding would feel
  // arbitrary). Null-proto (matching _computeFolderColors/_computeTagColors) so
  // a bucket literally named `__proto__`/`toString` counts as a plain key.
  if (state.colorMode === 'tag') {
    const counts = Object.create(null);
    for (const n of state.nodes) {
      if (n.tag == null) continue; // tagless nodes fall back to folder, no row
      counts[n.tag] = (counts[n.tag] || 0) + 1;
    }
    Object.keys(state.tagColors).forEach(tag => {
      const count = counts[tag] || 0;
      if (count === 0) return; // tag vanished from the vault; don't show a 0 row
      _appendFilterRow(panel, state, tag, _tagLabel(tag), state.tagColors[tag],
        count, state.hiddenTags, 'tag');
    });
    // Footnote when there are zero tags in the vault — otherwise tag mode just
    // shows the toggle + empty space, which reads as broken. Folder mode never
    // needs this (every vault has ≥1 folder bucket).
    if (!panel.querySelector('.graph-filter-row')) {
      const empty = document.createElement('div');
      empty.className = 'graph-filters-empty';
      empty.textContent = I18n.t('graph.no_tags');
      panel.appendChild(empty);
    }
  } else {
    const counts = Object.create(null);
    for (const n of state.nodes) counts[n.folder] = (counts[n.folder] || 0) + 1;
    Object.keys(state.folderColors).forEach(folder => {
      const count = counts[folder] || 0;
      if (count === 0) return;
      _appendFilterRow(panel, state, folder, _folderLabel(folder),
        state.folderColors[folder], count, state.hiddenFolders, 'folder');
    });
  }
}

// Group editor plus the timelapse button.
function _appendGroupRows(panel, state) {
  const groups = _graphGroups();
  const commit = next => {
    _saveGraphGroups(next);
    state.alpha = Math.max(state.alpha, 0.1);
    _kickGraph(state);
  };
  groups.forEach((group, i) => {
    const row = document.createElement('div');
    row.className = 'graph-group-row';
    const color = document.createElement('input');
    color.type = 'color';
    color.value = group.color;
    color.setAttribute('aria-label', I18n.t('canvas.color'));
    const query = document.createElement('input');
    query.type = 'text';
    query.value = group.query;
    query.placeholder = I18n.t('graph.group_query_placeholder');
    query.setAttribute('aria-label', query.placeholder);
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.textContent = '\u00d7';
    remove.title = I18n.t('graph.remove_group');
    remove.setAttribute('aria-label', remove.title);
    const update = () => commit(_graphGroups().map((g, j) =>
      j === i ? { query: query.value, color: color.value } : g));
    color.addEventListener('change', update);
    query.addEventListener('change', update);
    remove.addEventListener('click', ev => {
      ev.stopPropagation(); // the re-render detaches this button before the dismiss check
      commit(_graphGroups().filter((_, j) => j !== i));
      _renderGraphFilters(state);
    });
    row.append(color, query, remove);
    panel.appendChild(row);
  });
  // Not mode pills: a different class keeps them out of the Color-by toggle.
  const button = label => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'settings-btn';
    btn.textContent = label;
    return btn;
  };
  const add = button(I18n.t('graph.add_group'));
  add.addEventListener('click', ev => {
    ev.stopPropagation();
    commit([..._graphGroups(), { query: '', color: TAG_PALETTE[groups.length % TAG_PALETTE.length] }]);
    _renderGraphFilters(state);
  });
  const play = button(I18n.t('graph.timelapse'));
  play.addEventListener('click', () => {
    const leaf = state.container?.closest('[data-leaf-id]');
    if (leaf) playGraphTimelapse(leaf.dataset.leafId);
  });
  const actions = document.createElement('div');
  actions.className = 'graph-group-row';
  actions.append(add, play);
  panel.appendChild(actions);
}

// Build one Color-by pill button. `active` drives the .active class + the
// aria-pressed attribute (both convey the same state for CSS + screen readers).
function _modeButton(label, active) {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'graph-filters-mode-btn' + (active ? ' active' : '');
  btn.textContent = label;
  btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  return btn;
}

// Switch the active color mode. Re-filters in place (the active node set swaps
// to the new mode's hidden buckets), re-heats the sim gently so it re-settles
// the changed spring set without snapping positions, and re-renders the popover
// so the rows swap to the new mode's buckets. No full _renderGraph — settled
// positions survive the toggle.
function _setColorMode(state, mode) {
  if (state.colorMode === mode) return; // already there; avoid needless re-heat
  state.colorMode = mode;
  _applyGraphFilter(state);
  state.alpha = Math.max(state.alpha, 0.3);
  _kickGraph(state);
  _renderGraphFilters(state);
}

// Append one bucket row (folder or tag). Shared so the two modes render
// identically — only the label, color, count, and which hidden-set it toggles
// differ. `bucketKind` is 'folder'|'tag' and drives which dataset key + hidden
// set the click handler touches.
function _appendFilterRow(panel, state, key, label, color, count, hiddenSet, bucketKind) {
  const row = document.createElement('div');
  const isHidden = hiddenSet.has(key);
  row.className = 'graph-filter-row' + (isHidden ? ' off' : '');
  row.dataset.key = key;
  row.dataset.kind = bucketKind;

  const swatch = document.createElement('span');
  swatch.className = 'graph-filter-swatch';
  swatch.style.background = color;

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
    if (hiddenSet.has(key)) hiddenSet.delete(key);
    else hiddenSet.add(key);
    // Re-filter IN PLACE over the existing positioned nodes — no full
    // _renderGraph (which would re-randomize every node's position and reset
    // the layout). The running rAF loop reads state.activeNodes/resolvedEdges,
    // so this swap is picked up on the next frame. Gently re-heat the sim so
    // it re-settles the changed spring set without snapping positions.
    _applyGraphFilter(state);
    state.alpha = Math.max(state.alpha, 0.3);
    _kickGraph(state);
    _refreshFilterRowStates(state);
  });
  panel.appendChild(row);
}

// Flip the `.off` class on existing rows to match the current hidden set under
// the active mode, without rebuilding the panel. Used after a toggle so click
// focus and scroll position survive. Reads each row's dataset.key + the mode's
// hidden set so a row rendered under one mode isn't compared against the other
// mode's set.
function _refreshFilterRowStates(state) {
  if (!state.filtersPanel) return;
  const hidden = state.colorMode === 'tag' ? state.hiddenTags : state.hiddenFolders;
  state.filtersPanel.querySelectorAll('.graph-filter-row').forEach(row => {
    row.classList.toggle('off', hidden.has(row.dataset.key));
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
