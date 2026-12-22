/* ═══════════════════════════════════════════════════════
   JASPER UI — popouts.js
   Pop-out windows: one tab in its own OS window, working through the vault
   session of the window it came from (its owner).

   Owner side: popOutTab, closePopouts, reopenPopouts, registerPopoutListeners.
   The owner writes workspace.json; a pop-out only reports what it shows.
   closePopouts() must have answered true before the owner closes or switches
   vault: a pop-out can save only while the owner's session is alive.

   Pop-out side: requestPopoutReport, closePopoutWindow, popoutAllowsAction.

   Both windows can show one note. `state.sharesVault` makes every save compare
   the file first (mayOverwriteUnwatched), so text typed in one window is never
   replaced by an older copy in the other.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Views that need nothing but the file they show. A graph saves its colours
// into the vault config, and web pages and plugin views belong to the window
// that runs them.
const POPOUT_TAB_TYPES = new Set(['md', 'canvas', 'base', 'attachment']);
const POPOUT_REPORT_DEBOUNCE_MS = 500;

function canPopOut(tab) {
  return !!tab && !!tab.path && POPOUT_TAB_TYPES.has(tab.type) && !state.isFloatingWindow;
}

// ── Owner side ───────────────────────────────────────────

// Move one tab into its own window. The tab stays where it is until the new
// window exists AND its text is on disk (the new window reads the file).
async function popOutTab(leafId, tabId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf && leaf.kind === 'leaf' ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!canPopOut(tab) || state.popoutsClosing || state.vaultSwitching) return;
  const saved = async () => {
    if (tab.dirty) await saveActiveTab(tab.id, leafId); // reports its own failure
    return !tab.dirty;
  };
  if (!(await saved())) return;

  // Later ones open a little further down, so they do not cover each other.
  const n = state.workspace.floatingWindows.length;
  const entry = {
    x: 80 + n * 24, y: 80 + n * 24, width: 760, height: 620, maximized: false,
    tree: createLeaf([_deserializeTab(_serializeTab(tab))], tab.id),
  };
  try {
    entry.label = await api.openFloatingLeaf(_serializeNode(entry.tree), entry);
  } catch (err) {
    showToast(I18n.t('toast.popout_failed', { reason: err.message || err.code }));
    return;
  }
  state.workspace.floatingWindows.push(entry);
  requestSaveWorkspace();
  // Text typed while the window opened. If it cannot be saved the tab stays
  // too: the note is then open in both, which the compare before saving covers.
  if (await saved()) _closeTabNow(leafId, tabId);
}

// Open the windows of every stored pop-out that has none: after the vault
// opened, or after closePopouts() when the window stays after all.
function _respawnFloatingWindows() {
  state.popoutsClosing = false;
  for (const fw of state.workspace.floatingWindows || []) {
    if (fw.label) continue;
    api.openFloatingLeaf(_serializeNode(fw.tree), fw).then(
      label => { fw.label = label; },
      err => console.warn('[popout] reopening failed:', err));
  }
}

function reopenPopouts() {
  if (state.isFloatingWindow || !state.workspace) return;
  _respawnFloatingWindows();
}

function _popoutEntry(label) {
  return (state.workspace.floatingWindows || []).find(fw => fw.label === label);
}

function _applyPopoutState(entry, reported) {
  if (!entry || !reported) return;
  const tree = _deserializeNode(reported.tree);
  if (tree) entry.tree = tree;
  Object.assign(entry, reported.bounds || {}, { maximized: !!reported.maximized });
  requestSaveWorkspace();
}

// Close this window's pop-outs and wait until each has saved. Resolves false
// when the user kept unsaved text in one: the caller must then stop, and the
// ones already closed are open again. After true, either this window goes away
// or shows another vault, or the caller calls reopenPopouts().
async function closePopouts() {
  if (!state.sharesVault || state.isFloatingWindow) return true;
  state.popoutsClosing = true;
  let res;
  try {
    res = await api.closePopouts(false);
  } catch (err) {
    console.warn('[popout] closing failed:', err);
    res = { outcome: 'stuck', closed: [] };
  }
  for (const { label, state: last } of res.closed) {
    const entry = _popoutEntry(label);
    if (!entry) continue;
    _applyPopoutState(entry, last);
    delete entry.label;
  }
  if (res.outcome === 'closed') return true;
  if (res.outcome === 'stuck' && await _askToDropPopouts()) {
    try { await api.closePopouts(true); } catch (err) { console.warn('[popout] forced close failed:', err); }
    for (const fw of state.workspace.floatingWindows) delete fw.label;
    return true;
  }
  reopenPopouts();
  return false;
}

// A pop-out does not answer, so nobody knows whether its text is saved.
async function _askToDropPopouts() {
  try { return (await window.confirm(I18n.t('unsaved.discard_confirm'))) === true; } catch (_) { return false; }
}

function registerPopoutListeners() {
  if (!(window.__TAURI__ && window.__TAURI__.event)) return;
  listenThisWindow('popout://changed', (event) => {
    const { label, state: reported } = (event && event.payload) || {};
    _applyPopoutState(_popoutEntry(label), reported);
  });
  // The user closed it. (One closed by closePopouts() keeps its place.)
  listenThisWindow('popout://closed', (event) => {
    const entry = _popoutEntry(event && event.payload);
    if (!entry) return;
    state.workspace.floatingWindows = state.workspace.floatingWindows.filter(fw => fw !== entry);
    requestSaveWorkspace();
  });
}

// ── Pop-out side ─────────────────────────────────────────

let _popoutReportTimer = null;

// Its tabs changed. Stands in for requestSaveWorkspace in a pop-out.
function requestPopoutReport() {
  clearTimeout(_popoutReportTimer);
  const leaf = state.workspace.root;
  // The last tab was closed: an empty pop-out has no use.
  if (leaf.kind === 'leaf' && leaf.tabs.every(t => t.type === 'empty')) {
    window.__TAURI__.window.getCurrentWindow().close();
    return;
  }
  _popoutReportTimer = setTimeout(reportPopout, POPOUT_REPORT_DEBOUNCE_MS);
}

async function reportPopout() {
  clearTimeout(_popoutReportTimer);
  try {
    await api.popoutReport(_serializeNode(state.workspace.root));
  } catch (err) { console.warn('[popout] report failed:', err); }
}

// Commands that work on the note in front of the user. Everything else needs
// what only the owner has loaded (file tree, bookmarks, plugins, settings);
// from here it would act on nothing, or save an empty copy over the real one.
const _POPOUT_ACTIONS = new Set([
  'close-tab', 'close-pane', 'open-pane-menu', 'tab-overflow',
  'toggle-reading-view', 'open-reading-view', 'open-editing-view', 'open-source-mode',
  'toggle-reading-source', 'cycle-view-mode',
  'canvas-add-blank', 'canvas-add-group', 'canvas-add-link', 'export-canvas-png',
  'toggle-bold', 'toggle-italic', 'toggle-strikethrough', 'toggle-highlight', 'toggle-code',
  'toggle-comment', 'toggle-blockquote', 'toggle-bullet-list', 'toggle-numbered-list', 'toggle-checklist',
  'set-heading-1', 'set-heading-2', 'set-heading-3',
  'insert-callout', 'insert-code-block', 'insert-table', 'insert-horizontal-rule', 'insert-math-block',
  'insert-footnote', 'insert-wikilink', 'insert-link', 'insert-current-date', 'insert-current-time',
  'close-error-dialog', 'close-help', 'confirm-delete-cancel',
]);

// False (and says so) for a command that belongs in the main window.
function popoutAllowsAction(action) {
  if (_POPOUT_ACTIONS.has(action)) return true;
  showToast(I18n.t('toast.popout_use_main'));
  return false;
}
