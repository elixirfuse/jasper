/* ═══════════════════════════════════════════════════════
   JASPER UI — sidebar_views.js
   Sidebar ItemView host: a registry of dockable views (Outline, Outgoing
   links, Tags, Properties, Bookmarks) that can live in either sidebar, be
   moved between them (tab right-click -> "Move to ... sidebar"), and, for
   file-linked views, be pinned to the file they currently show (Obsidian's
   "linked view" pin).

   Placement is persisted in the workspace document as
   `leftSidebar.views` / `rightSidebar.views` (arrays of view ids). Rust keeps
   those keys through its typed round-trip via SidebarState's
   `#[serde(flatten)] extra`; workspace.js (de)serializes them. Absent keys
   fall back to each view's `defaultSide`.

   Tab buttons reuse the existing per-side patterns so no new switching code
   is needed: left = `.header-icon[data-panel][data-action=toggle-panel]` in
   `.header-left`; right = `.right-panel-tab[data-right-panel]` in
   `.right-panel-tabs`. Panels are `#panel-<id>.panel-view` inside the side's
   aside.

   Load order: after properties.js (_escapeHtml via file_tree.js, _basename)
   and panels_ui.js (switchRightPanelView); before views.js/actions.js, which
   call refreshSidebarViews() at runtime only.
   ═══════════════════════════════════════════════════════ */

'use strict';

// id -> { id, titleKey, icon, pluginId, defaultSide, followsFile, render(body, ctx),
//        tools: [{ action, titleKey, icon }] }  (extra panel-toolbar buttons)
const sidebarViewRegistry = new Map();
// id -> pinned vault path (session-only; a pin is a per-device view state).
const sidebarViewPins = new Map();
// id -> monotonically increasing render token, so a slow async render for an
// old file never overwrites a newer one.
const sidebarViewSeq = new Map();

function registerSidebarView(def) {
  if (!def || !def.id || typeof def.render !== 'function') return;
  sidebarViewRegistry.set(def.id, def);
}

// Pure: resolve which side each registered view lives on. `saved` is
// { left: [...ids], right: [...ids] } (either may be missing/garbage). A view
// listed on both sides keeps the first (left) placement; unlisted views fall
// back to their defaultSide. Exposed for headless tests.
function _resolveSidebarPlacement(saved, defs) {
  const out = {};
  const take = (side) => {
    const ids = saved && Array.isArray(saved[side]) ? saved[side] : [];
    for (const id of ids) {
      if (typeof id === 'string' && defs.has(id) && !(id in out)) out[id] = side;
    }
  };
  take('left');
  take('right');
  for (const [id, def] of defs) {
    if (!(id in out)) out[id] = def.defaultSide === 'left' ? 'left' : 'right';
  }
  return out;
}

function _sidebarPlacement() {
  const ws = state.workspace || {};
  return _resolveSidebarPlacement({
    left: ws.leftSidebar && ws.leftSidebar.views,
    right: ws.rightSidebar && ws.rightSidebar.views,
  }, sidebarViewRegistry);
}

function _persistSidebarPlacement(placement) {
  if (!state.workspace) return;
  const left = [], right = [];
  for (const [id, side] of Object.entries(placement)) (side === 'left' ? left : right).push(id);
  state.workspace.leftSidebar = Object.assign({}, state.workspace.leftSidebar, { views: left });
  state.workspace.rightSidebar = Object.assign({}, state.workspace.rightSidebar, { views: right });
  requestSaveWorkspace();
}

function _sidebarViewEnabled(def) {
  const states = state.corePluginStates;
  return !def.pluginId || !states || states[def.pluginId] !== false;
}

// Build (or rebuild) every registered view's tab button + panel on its side.
// Idempotent: removes previous instances first. Safe to call after a
// workspace load, a move, or a core-plugin toggle.
function mountSidebarViews() {
  const placement = _sidebarPlacement();
  for (const [id, def] of sidebarViewRegistry) {
    document.querySelectorAll(`[data-sidebar-view-tab="${id}"]`).forEach(el => el.remove());
    const oldPanel = document.getElementById('panel-' + id);
    const wasActive = !!(oldPanel && oldPanel.classList.contains('active'));
    if (oldPanel) oldPanel.remove();
    if (!_sidebarViewEnabled(def)) continue;

    const side = placement[id];
    const title = I18n.t(def.titleKey);
    const tab = document.createElement('button');
    tab.dataset.sidebarViewTab = id;
    tab.title = title;
    tab.setAttribute('aria-label', title);
    tab.dataset.i18nTitle = def.titleKey;
    tab.dataset.i18nAriaLabel = def.titleKey;
    tab.innerHTML = def.icon;
    if (side === 'left') {
      tab.className = 'header-icon';
      tab.dataset.panel = id;
      tab.dataset.action = 'toggle-panel';
      document.querySelector('.header-left')?.appendChild(tab);
    } else {
      tab.className = 'right-panel-tab';
      tab.dataset.rightPanel = id;
      document.querySelector('.right-panel-tabs')?.appendChild(tab);
    }

    const panel = document.createElement('div');
    panel.className = 'panel-view sidebar-view' + (wasActive ? ' active' : '');
    panel.id = 'panel-' + id;
    panel.setAttribute('role', 'region');
    panel.setAttribute('aria-label', title);
    const pinBtn = def.followsFile
      ? `<button class="panel-tool sidebar-view-pin" data-action="toggle-sidebar-view-pin" data-view="${id}" title="${_escapeHtml(I18n.t('sidebar_views.pin'))}" aria-label="${_escapeHtml(I18n.t('sidebar_views.pin'))}" aria-pressed="false" data-i18n-title="sidebar_views.pin" data-i18n-aria-label="sidebar_views.pin">` +
        `<svg viewBox="0 0 24 24"><line x1="12" y1="17" x2="12" y2="22"/><path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z"/></svg></button>`
      : '';
    panel.innerHTML =
      `<div class="panel-header"><span class="panel-title" data-i18n-text="${def.titleKey}">${_escapeHtml(title)}</span>` +
      `<div class="panel-toolbar">${_toolButtonsHtml(def)}${pinBtn}` +
      `<button class="panel-tool" data-action="close-sidebar-view" data-view="${id}" title="${_escapeHtml(I18n.t('generic.close'))}" aria-label="${_escapeHtml(I18n.t('generic.close'))}" data-i18n-title="generic.close" data-i18n-aria-label="generic.close">` +
      `<svg viewBox="0 0 24 24"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg></button>` +
      `</div></div>` +
      `<div class="sidebar-view-pinned hidden" data-role="pinned-label"></div>` +
      `<div class="sidebar-view-body" data-role="sidebar-body"></div>`;
    (side === 'left' ? $('left-panel') : $('right-panel'))?.appendChild(panel);
    _syncPinUi(id);
    if (wasActive) {
      if (side === 'left') tab.classList.add('active');
      else switchRightPanelView(id);
    }
  }
  refreshSidebarViews();
}

function _toolButtonsHtml(def) {
  return (def.tools || []).map(t => {
    const label = _escapeHtml(I18n.t(t.titleKey));
    return `<button class="panel-tool" data-action="${t.action}" title="${label}" aria-label="${label}" data-i18n-title="${t.titleKey}" data-i18n-aria-label="${t.titleKey}">${t.icon}</button>`;
  }).join('');
}

function _sidebarViewVisible(id) {
  const panel = document.getElementById('panel-' + id);
  if (!panel || !panel.classList.contains('active')) return false;
  const aside = panel.closest('aside');
  return !!aside && !aside.classList.contains('collapsed');
}

// The file a file-linked view shows: its pin, else the focused leaf's tab.
function _sidebarViewContext(id) {
  const tab = _activeTab();
  const pinned = sidebarViewPins.get(id) || null;
  if (pinned) {
    // A pinned view keeps reading the live buffer when that file is open.
    const open = _findOpenTabByPath(pinned);
    return { path: pinned, content: open ? open.content : null, pinned: true };
  }
  const isFile = tab && tab.path != null && tab.type !== 'graph' && tab.type !== 'canvas' && tab.type !== 'empty';
  return { path: isFile ? tab.path : null, content: isFile ? tab.content : null, pinned: false };
}

function _findOpenTabByPath(path) {
  if (!state.workspace) return null;
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    const leaf = findNodeById(state.workspace.root, leafId);
    const t = leaf && leaf.tabs.find(x => x.path === path);
    if (t) return t;
  }
  return null;
}

// Re-render every visible view (or just `onlyId`). Hidden views render
// lazily when they become visible, so this is cheap to call often.
function refreshSidebarViews(onlyId) {
  for (const [id, def] of sidebarViewRegistry) {
    if (onlyId && id !== onlyId) continue;
    if (!_sidebarViewVisible(id)) continue;
    const body = document.querySelector(`#panel-${id} [data-role="sidebar-body"]`);
    if (!body) continue;
    const seq = (sidebarViewSeq.get(id) || 0) + 1;
    sidebarViewSeq.set(id, seq);
    const ctx = _sidebarViewContext(id);
    ctx.isCurrent = () => sidebarViewSeq.get(id) === seq;
    try {
      const p = def.render(body, ctx);
      if (p && typeof p.catch === 'function') p.catch(() => { /* transient; keep last render */ });
    } catch (err) {
      console.warn(`[sidebar_views] render ${id} failed`, err);
    }
  }
}

// Debounced variant for high-frequency triggers (editor keystrokes).
let _sidebarRefreshTimer = null;
function scheduleSidebarViewsRefresh() {
  clearTimeout(_sidebarRefreshTimer);
  _sidebarRefreshTimer = setTimeout(() => refreshSidebarViews(), 250);
}

function toggleSidebarViewPin(id) {
  if (sidebarViewPins.has(id)) {
    sidebarViewPins.delete(id);
  } else {
    const ctx = _sidebarViewContext(id);
    if (!ctx.path) return;
    sidebarViewPins.set(id, ctx.path);
  }
  _syncPinUi(id);
  refreshSidebarViews(id);
}

// A vault switch: the pinned paths belong to the old vault.
function clearSidebarViewPins() {
  const ids = [...sidebarViewPins.keys()];
  sidebarViewPins.clear();
  ids.forEach(_syncPinUi);
}

// A file or folder was renamed: pins on it, or under it, follow.
function remapSidebarViewPins(oldRel, newRel) {
  let changed = false;
  for (const [id, path] of sidebarViewPins) {
    if (path !== oldRel && !path.startsWith(oldRel + '/')) continue;
    sidebarViewPins.set(id, newRel + path.slice(oldRel.length));
    _syncPinUi(id);
    changed = true;
  }
  // Rows carry the path they open. Debounced, so the open tabs are re-pointed first.
  if (changed) scheduleSidebarViewsRefresh();
}

function _syncPinUi(id) {
  const panel = document.getElementById('panel-' + id);
  if (!panel) return;
  const pinned = sidebarViewPins.get(id) || null;
  const btn = panel.querySelector('.sidebar-view-pin');
  if (btn) {
    btn.classList.toggle('active', !!pinned);
    btn.setAttribute('aria-pressed', String(!!pinned));
  }
  const label = panel.querySelector('[data-role="pinned-label"]');
  if (label) {
    label.classList.toggle('hidden', !pinned);
    label.textContent = pinned ? I18n.t('sidebar_views.pinned_to', { name: _basename(pinned) }) : '';
  }
}

function moveSidebarView(id, side) {
  const placement = _sidebarPlacement();
  if (!(id in placement) || placement[id] === side) return;
  placement[id] = side;
  _persistSidebarPlacement(placement);
  mountSidebarViews();
  openSidebarView(id);
}

// Reveal a view: open its sidebar and activate its tab.
function openSidebarView(id) {
  const side = _sidebarPlacement()[id];
  if (side === 'left') {
    setLeftPanel(true);
    state.activePanel = id;
    $$('.header-icon[data-panel]').forEach(b => b.classList.toggle('active', b.dataset.panel === id));
    $$('#left-panel .panel-view').forEach(v => v.classList.toggle('active', v.id === 'panel-' + id));
  } else {
    setRightPanel(true);
    switchRightPanelView(id);
  }
  refreshSidebarViews(id);
}

function closeSidebarView(id) {
  const side = _sidebarPlacement()[id];
  if (side === 'left') {
    // Same fallback the static Bookmarks close button used: back to Files.
    state.activePanel = 'file-explorer';
    $$('.header-icon[data-panel]').forEach(b => b.classList.toggle('active', b.dataset.panel === 'file-explorer'));
    $$('#left-panel .panel-view').forEach(v => v.classList.toggle('active', v.id === 'panel-file-explorer'));
  } else {
    setRightPanel(false);
  }
}

// Right-click a view's tab -> move it to the other sidebar.
function setupSidebarViewEvents() {
  document.addEventListener('contextmenu', e => {
    const tab = e.target.closest('[data-sidebar-view-tab]');
    if (!tab) return;
    e.preventDefault();
    e.stopPropagation();
    const id = tab.dataset.sidebarViewTab;
    const side = _sidebarPlacement()[id];
    const target = side === 'left' ? 'right' : 'left';
    showContextMenu(e.clientX, e.clientY, [{
      label: I18n.t(target === 'left' ? 'sidebar_views.move_left' : 'sidebar_views.move_right'),
      action: () => moveSidebarView(id, target),
    }]);
  });
  // Tab activation on either side renders the newly visible view.
  document.addEventListener('click', e => {
    if (e.target.closest('[data-sidebar-view-tab], .right-panel-tab, .header-icon[data-panel]')) {
      setTimeout(() => refreshSidebarViews(), 0);
    }
  });
}
