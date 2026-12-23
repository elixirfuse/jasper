/* ═══════════════════════════════════════════════════════
   JASPER UI — panels_ui.js
   Left/right sidebar panels toggles and tab switching.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _isNarrowViewport() {
  return typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(max-width: 760px)').matches;
}

// ── Left panel toggle ────────────────────────────────────
function setLeftPanel(open, opts) {
  opts = opts || {};
  if (open && !opts.silent && _isNarrowViewport() && state.rightPanelOpen) {
    setRightPanel(false, { silent: true });
  }
  state.leftPanelOpen = open;
  const leftPanel = $('left-panel');
  if (leftPanel) {
    // Obsidian compat: sidebars toggle .is-collapsed (jasper's .collapsed
    // predates the compat layer; both stay in sync).
    leftPanel.classList.toggle('collapsed', !open);
    leftPanel.classList.toggle('is-collapsed', !open);
    leftPanel.setAttribute('aria-hidden', (!open).toString());
  }
  const collapseBtn = $('ribbon-collapse-btn');
  if (collapseBtn) collapseBtn.classList.toggle('sidebar-closed', !open);
  // Mirror into the persisted workspace document (EH-0013) so the sidebar
  // state survives a restart. `opts.silent` skips the save trigger — used
  // when applying a just-loaded state, not a fresh user change.
  if (state.workspace) {
    // Keep the rest: `views` is where the user put each sidebar view.
    state.workspace.leftSidebar = Object.assign({}, state.workspace.leftSidebar, { collapsed: !open });
    if (!opts.silent) requestSaveWorkspace();
  }
  if (!opts.silent) {
    window.__pluginApp?.workspace?.trigger?.('layout-change');
    // The editor area changes width with the sidebar.
    window.__pluginApp?.workspace?.trigger?.('resize');
  }
}

// ── Right panel toggle (EH-0013 §6 right-sidedock) ──────
// Mirrors setLeftPanel one-for-one: toggles the .collapsed class on
// #right-panel, mirrors into state.workspace.rightSidebar, debounced save
// unless `opts.silent`. Kept as a sibling rather than parameterizing
// setLeftPanel — the left version has 6 existing call sites (actions.js,
// main.js) and a ribbon-button side-effect (#ribbon-collapse-btn dimming)
// the right side doesn't share, so parameterizing would churn those sites
// for no readability gain.
function setRightPanel(open, opts) {
  opts = opts || {};
  if (open && !opts.silent && _isNarrowViewport() && state.leftPanelOpen) {
    setLeftPanel(false, { silent: true });
  }
  state.rightPanelOpen = open;
  const rightPanel = $('right-panel');
  if (rightPanel) {
    rightPanel.classList.toggle('collapsed', !open);
    rightPanel.classList.toggle('is-collapsed', !open);
    rightPanel.setAttribute('aria-hidden', (!open).toString());
  }
  if (state.workspace) {
    state.workspace.rightSidebar = Object.assign({}, state.workspace.rightSidebar, { collapsed: !open });
    if (!opts.silent) requestSaveWorkspace();
  }
  if (!opts.silent) {
    window.__pluginApp?.workspace?.trigger?.('layout-change');
    // The editor area changes width with the sidebar.
    window.__pluginApp?.workspace?.trigger?.('resize');
  }
}

// ── Right-panel tab switching ────────────────────────────
// Mirrors the left panel's toggle-panel pattern: clicking a
// .right-panel-tab shows its matching #panel-<name> and activates
// that tab, hiding the others.

function switchRightPanelView(viewName) {
  // Update tab active states
  for (const tab of document.querySelectorAll('.right-panel-tab')) {
    const target = tab.dataset.rightPanel;
    tab.classList.toggle('active', target === viewName);
  }
  // Show/hide panel views
  for (const pv of document.querySelectorAll('#right-panel .panel-view')) {
    const match = pv.id.replace('panel-', '');
    pv.classList.toggle('active', match === viewName);
  }
}

// ── Advanced Tables panel toggle ─────────────────────────
// Opens the right sidebar and switches it to the Advanced Tables view.
// If the right sidebar is already open on Advanced Tables, closes it.
// If open on a different view, switches to Advanced Tables.

function toggleAdvancedTablesPanel() {
  const rightPanel = $('right-panel');
  if (!rightPanel) return;

  const isCollapsed = rightPanel.classList.contains('collapsed');
  const advancedTab = document.querySelector('[data-right-panel="advanced-tables"]');
  const isAdvancedActive = advancedTab && advancedTab.classList.contains('active');

  if (!isCollapsed && isAdvancedActive) {
    // Already showing Advanced Tables — close the sidebar
    setRightPanel(false);
  } else {
    // Open sidebar + switch to Advanced Tables view
    if (isCollapsed) setRightPanel(true);
    switchRightPanelView('advanced-tables');
  }
}

// ── Responsive overlay drawers (narrow viewports <= 760px) ──
let _responsiveDrawersBound = false;
function setupResponsiveDrawers() {
  if (_responsiveDrawersBound) return;
  _responsiveDrawersBound = true;

  document.addEventListener('click', e => {
    if (!_isNarrowViewport()) return;
    if (!state.leftPanelOpen && !state.rightPanelOpen) return;
    const target = e.target;
    if (!target || typeof target.closest !== 'function') return;
    if (target.closest('#left-panel, #right-panel, #ribbon, .header-bar')) return;
    if (!target.closest('#workspace-root-mount')) return;
    if (state.leftPanelOpen) setLeftPanel(false);
    if (state.rightPanelOpen) setRightPanel(false);
  });

  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if (!_isNarrowViewport()) return;
    if (!state.leftPanelOpen && !state.rightPanelOpen) return;
    if (document.querySelector('.modal-overlay:not(.hidden), .transfer-overlay:not(.hidden), #context-menu:not(.hidden), .modal-container.plugin-modal')) {
      return;
    }
    if (state.leftPanelOpen) setLeftPanel(false);
    if (state.rightPanelOpen) setRightPanel(false);
  });
}
