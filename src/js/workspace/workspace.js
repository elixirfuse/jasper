/* ═══════════════════════════════════════════════════════
   JASPER UI — workspace.js
   Workspace split-tree data model (EH-0013): split/leaf nodes, traversal,
   split/close/resize mutations, and serialize/deserialize for
   .jasper/workspace.json persistence. Pure functions operating on an
   explicit workspace object — no global `state` coupling here; wiring
   `state.workspace` to these functions happens where tabs/panes are
   actually rendered.
   ═══════════════════════════════════════════════════════ */

'use strict';

const MIN_PANE_PERCENT = 10;

// Monotonic per-kind counters, not Date.now()-based: rapid successive splits
// (e.g. a user holding a split hotkey) can land within the same millisecond
// and Date.now()-derived ids would collide.
const _idCounters = Object.create(null);
function _nextWorkspaceId(prefix) {
  const n = (_idCounters[prefix] || 0) + 1;
  _idCounters[prefix] = n;
  return `${prefix}-${n}`;
}

// Restored ids must advance the counters, or the first new tab after a restart
// reuses one and every lookup by id resolves to the older tab. Files already
// saved with such a pair are repaired by renaming the later one.
function _claimRestoredIds(root) {
  const nodes = [];
  (function walk(node) {
    if (!node) return;
    nodes.push(node, ...(node.tabs || []));
    (node.children || []).forEach(walk);
  })(root);
  for (const { id } of nodes) {
    const m = /^([a-z]+(?:-[a-z]+)*)-(\d+)$/.exec(id);
    if (m) _idCounters[m[1]] = Math.max(_idCounters[m[1]] || 0, Number(m[2]));
  }
  const seen = new Set();
  for (const item of nodes) {
    if (seen.has(item.id)) item.id = _nextWorkspaceId(item.id.split('-')[0]);
    seen.add(item.id);
  }
}

// ── Constructors ─────────────────────────────────────────
function createEmptyTab() {
  return { id: _nextWorkspaceId('tab'), title: 'New tab', type: 'empty', path: null, dirty: false, content: '' };
}

function createLeaf(tabs, activeTabId) {
  const leafTabs = tabs && tabs.length ? tabs : [createEmptyTab()];
  return {
    kind: 'leaf',
    id: _nextWorkspaceId('leaf'),
    tabs: leafTabs,
    activeTabId: activeTabId != null ? activeTabId : leafTabs[leafTabs.length - 1].id,
  };
}

function createSplit(direction, children, sizes) {
  return {
    kind: 'split',
    id: _nextWorkspaceId('split'),
    direction,
    children,
    sizes: sizes || children.map(() => 100 / children.length),
  };
}

// Today's seeded pathless tabs (Release Notes/Welcome), used to construct a
// brand-new workspace when no `.jasper/workspace.json` exists yet.
function createInitialWorkspace() {
  const releaseNotes = { id: 'release-notes', title: 'Release Notes 0.1.0', type: 'md', path: null, dirty: false, content: '' };
  const welcome = { id: 'welcome', title: 'Welcome', type: 'md', path: null, dirty: false, content: '' };
  const root = createLeaf([releaseNotes, welcome], 'welcome');
  // rightSidebar defaults collapsed: existing users shouldn't see a new empty
  // panel appear on first load after this ships. Mirrors the Rust default_tree.
  // floatingWindows starts empty — no detached OS-level windows on a brand-new
  // workspace (EH-0001 schema only; window spawning is a later dependent).
  return { root, activeLeafId: root.id, leftSidebar: { collapsed: false }, rightSidebar: { collapsed: true }, floatingWindows: [] };
}

// A single fresh empty leaf — the safe fallback for a corrupt/garbage
// persisted workspace.json (mirrors the Rust side's WorkspaceState::default_tree).
function createEmptyWorkspace() {
  const root = createLeaf([createEmptyTab()], null);
  return { root, activeLeafId: root.id, leftSidebar: { collapsed: false }, rightSidebar: { collapsed: true }, floatingWindows: [] };
}

// ── Traversal ─────────────────────────────────────────────
function findNodeById(root, id) {
  if (!root) return null;
  if (root.id === id) return root;
  if (root.kind === 'split') {
    for (const child of root.children) {
      const found = findNodeById(child, id);
      if (found) return found;
    }
  }
  return null;
}

// Returns the root-to-target chain as an array of {node, parent, index}
// frames (index = this node's position in parent.children; null for root).
// Empty array if targetId isn't found.
function findPath(root, targetId) {
  const path = [];
  function walk(node, parent, index) {
    path.push({ node, parent, index });
    if (node.id === targetId) return true;
    if (node.kind === 'split') {
      for (let i = 0; i < node.children.length; i++) {
        if (walk(node.children[i], node, i)) return true;
      }
    }
    path.pop();
    return false;
  }
  return walk(root, null, null) ? path : [];
}

function findFirstLeafId(root) {
  if (!root) return null;
  if (root.kind === 'leaf') return root.id;
  for (const child of root.children) {
    const id = findFirstLeafId(child);
    if (id) return id;
  }
  return null;
}

function getAllLeafIds(root) {
  const ids = [];
  (function walk(node) {
    if (node.kind === 'leaf') { ids.push(node.id); return; }
    node.children.forEach(walk);
  })(root);
  return ids;
}

// Resolve the focused leaf. activeLeafId can be transiently dangling during
// pane-close mutations (deserializeWorkspace repairs it on load, but a mid-op
// tick may not); fall back to the first leaf so the many bare `_activeLeaf().id`
// call sites never throw on a null. Returns null only for a leaf-less tree.
function getActiveLeaf(workspace) {
  if (!workspace || !workspace.root) return null;
  const leaf = findNodeById(workspace.root, workspace.activeLeafId);
  if (leaf) return leaf;
  const firstId = findFirstLeafId(workspace.root);
  return firstId ? findNodeById(workspace.root, firstId) : null;
}

// ── Split/close/resize mutations ─────────────────────────
// Redistribute a split's children evenly (TODO's setDimension(100/children.length)).
function equalizeSizes(splitNode) {
  const n = splitNode.children.length;
  splitNode.sizes = n > 0 ? splitNode.children.map(() => 100 / n) : [];
}

// Splits `leafId`'s pane in `direction`, opening a fresh empty tab in the new
// pane (never a duplicate of the source leaf's tabs — two live tab objects
// sharing one `path` with independently-mutated `dirty`/`content` would race).
// Returns the new leaf's id.
function splitLeaf(workspace, leafId, direction) {
  const path = findPath(workspace.root, leafId);
  if (!path.length) return null;
  const frame = path[path.length - 1];
  const newLeaf = createLeaf([createEmptyTab()], null);

  if (frame.parent && frame.parent.direction === direction) {
    frame.parent.children.splice(frame.index + 1, 0, newLeaf);
    equalizeSizes(frame.parent);
  } else {
    const wrapper = createSplit(direction, [frame.node, newLeaf], [50, 50]);
    if (frame.parent) {
      frame.parent.children[frame.index] = wrapper;
    } else {
      workspace.root = wrapper;
    }
  }
  workspace.activeLeafId = newLeaf.id;
  return newLeaf.id;
}

// Closes an entire leaf (pane), pruning the tree per TODO's rule: a split
// with 1 child left collapses into that child; a split with 0 children left
// is itself removed from its parent (recursively). Closing the last leaf in
// the whole tree resets to a fresh single empty leaf — the app must never
// have zero panes.
// Write a leaf's pending debounced editor/canvas saves while its tabs are still
// in the tree: once the leaf is gone the timer's lookup finds nothing and the
// last ~500ms of edits are dropped (the quit flush cannot find them either).
// Same as closeTabInLeaf; both helpers load later (editor_ui.js, canvas).
function _flushLeafSaves(leafId) {
  if (typeof flushPendingSave === 'function') flushPendingSave(leafId);
  if (typeof flushCanvasSave === 'function') flushCanvasSave(leafId);
}

// Every close the user asks for goes through here. The flush in the functions
// below is not awaited: when that save failed, its error arrived after the tab
// and its text were gone. `pick` says which of the leaf's tabs `close` drops.
// With nothing unsaved it closes at once (synchronously); otherwise it saves
// first, and asks before closing over text that could not be saved. A tab held
// by a conflict needs no question: external_conflict.js keeps its text.
function closeWhenSaved(leafId, pick, close) {
  const leafNow = () => findNodeById(state.workspace.root, leafId);
  const unsaved = () => ((leafNow() || {}).tabs || []).filter(t => t.dirty && !t._conflict && pick(t));
  // Text still in a canvas card's editor marks its tab unsaved only now.
  const canvas = typeof _canvasStateFor === 'function' ? _canvasStateFor(leafId) : null;
  if (canvas && typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(canvas);
  if (!unsaved().length) { close(); return; }
  return _saveThenClose(leafId, unsaved, () => { if (leafNow()) close(); });
}

async function _saveThenClose(leafId, unsaved, close) {
  const closing = unsaved();
  if (closing.some(t => t._closing)) return; // a second click while the first one saves
  for (const t of closing) t._closing = true;
  try {
    const failed = new Set();
    // Typing may go on during a save, so look again until nothing new is left.
    for (let tab; (tab = unsaved().find(t => !failed.has(t)));) {
      const version = tab._version;
      await saveActiveTab(tab.id, leafId);
      if (tab.dirty && tab._version === version) failed.add(tab);
    }
    if (unsaved().length && (await window.confirm(I18n.t('unsaved.discard_confirm'))) !== true) return;
    close();
  } catch (err) {
    console.warn('[close] kept the tab open:', err);
  } finally {
    for (const t of closing) delete t._closing;
  }
}

function closeLeaf(workspace, leafId) {
  const path = findPath(workspace.root, leafId);
  if (!path.length) return;
  _flushLeafSaves(leafId);
  const leafFrame = path[path.length - 1];

  if (!leafFrame.parent) {
    // The leaf was the entire root.
    workspace.root = createLeaf([createEmptyTab()], null);
    workspace.activeLeafId = workspace.root.id;
    return;
  }

  leafFrame.parent.children.splice(leafFrame.index, 1);
  leafFrame.parent.sizes.splice(leafFrame.index, 1);

  // Walk back up the path (closest ancestor first), collapsing/pruning.
  for (let i = path.length - 2; i >= 0; i--) {
    const { node: split, parent, index } = path[i];
    if (split.children.length === 0) {
      if (parent) {
        parent.children.splice(index, 1);
        parent.sizes.splice(index, 1);
        continue; // keep walking up; this ancestor may now also be empty
      }
      workspace.root = createLeaf([createEmptyTab()], null);
      workspace.activeLeafId = workspace.root.id;
      return;
    }
    if (split.children.length === 1) {
      const onlyChild = split.children[0];
      if (parent) {
        parent.children[index] = onlyChild;
      } else {
        workspace.root = onlyChild;
      }
    } else {
      equalizeSizes(split);
    }
    break;
  }

  workspace.activeLeafId = findFirstLeafId(workspace.root);
}

function closeTabInLeaf(workspace, leafId, tabId) {
  const leaf = findNodeById(workspace.root, leafId);
  if (!leaf || leaf.kind !== 'leaf') return;
  // Flush a pending debounced save before removing the tab, or the queued
  // write fires against a tab that no longer exists and the last edit is lost.
  // (defined in editor_ui.js; guard since workspace.js loads earlier.)
  if (typeof flushPendingSave === 'function') flushPendingSave(leafId);
  // Same for a pending canvas save (defined in canvas.js, also loads later).
  if (typeof flushCanvasSave === 'function') flushCanvasSave(leafId);
  leaf.tabs = leaf.tabs.filter(t => t.id !== tabId);
  if (leaf.tabs.length === 0) {
    closeLeaf(workspace, leafId);
    return;
  }
  if (leaf.activeTabId === tabId) {
    leaf.activeTabId = leaf.tabs[leaf.tabs.length - 1].id;
  }
}

function closeOtherTabs(workspace, leafId, keepTabId) {
  const leaf = findNodeById(workspace.root, leafId);
  if (!leaf || leaf.kind !== 'leaf') return;
  _flushLeafSaves(leafId);
  leaf.tabs = leaf.tabs.filter(t => t.id === keepTabId);
  leaf.activeTabId = keepTabId;
}

function closeAllTabsInLeaf(workspace, leafId) {
  closeLeaf(workspace, leafId);
}

function togglePinTab(workspace, leafId, tabId) {
  const leaf = findNodeById(workspace.root, leafId);
  if (!leaf || leaf.kind !== 'leaf') return;
  const tab = leaf.tabs.find(t => t.id === tabId);
  if (tab) tab.pinned = !tab.pinned;
}

function moveTabToLeaf(workspace, tabId, fromLeafId, toLeafId, index) {
  const fromLeaf = findNodeById(workspace.root, fromLeafId);
  const toLeaf = findNodeById(workspace.root, toLeafId);
  if (!fromLeaf || !toLeaf || fromLeaf.kind !== 'leaf' || toLeaf.kind !== 'leaf') return;
  const tabIdx = fromLeaf.tabs.findIndex(t => t.id === tabId);
  if (tabIdx === -1) return;
  // Flush any pending debounced save on the SOURCE leaf before moving the tab.
  // The editor/canvas save timer closes over fromLeafId; if this is the last
  // tab out, closeLeaf removes fromLeafId from the tree, so the orphaned timer
  // later resolves findNodeById(fromLeafId)->null and the last ~500ms of edits
  // vanish. Mirrors closeTabInLeaf. (defined later in editor_ui.js/canvas.js.)
  if (typeof flushPendingSave === 'function') flushPendingSave(fromLeafId);
  if (typeof flushCanvasSave === 'function') flushCanvasSave(fromLeafId);
  const [tab] = fromLeaf.tabs.splice(tabIdx, 1);
  const insertAt = index != null ? index : toLeaf.tabs.length;
  toLeaf.tabs.splice(insertAt, 0, tab);
  toLeaf.activeTabId = tab.id;

  if (fromLeaf.tabs.length === 0) {
    closeLeaf(workspace, fromLeafId);
    workspace.activeLeafId = toLeafId;
  } else {
    if (fromLeaf.activeTabId === tabId) {
      fromLeaf.activeTabId = fromLeaf.tabs[fromLeaf.tabs.length - 1].id;
    }
    workspace.activeLeafId = toLeafId;
  }
}

// Same-leaf reorder (drag a tab left/right within its own strip). Kept separate
// from moveTabToLeaf: that helper computes its insert index against the
// post-splice array WITHOUT the from<toIndex decrement, and its
// "last tab out → closeLeaf" branch is wrong semantics for a same-leaf move.
// `toIndex` is a position in the ORIGINAL tabs array (0..len).
function reorderTabInLeaf(workspace, leafId, tabId, toIndex) {
  const leaf = findNodeById(workspace.root, leafId);
  if (!leaf || leaf.kind !== 'leaf') return;
  const from = leaf.tabs.findIndex(t => t.id === tabId);
  if (from === -1) return;
  const [tab] = leaf.tabs.splice(from, 1);
  let idx = toIndex;
  if (from < idx) idx--; // removal shifted every trailing tab left by one
  idx = Math.max(0, Math.min(idx, leaf.tabs.length));
  leaf.tabs.splice(idx, 0, tab);
  leaf.activeTabId = tabId;
}

// ── Serialize / deserialize (.jasper/workspace.json wire shape) ──────────
// Only these fields round-trip to disk; dirty/content/_renderedHtml/vim are
// session-only editor state, never persisted (matches the Rust WorkspaceTab
// struct, which doesn't even declare those fields).
function _serializeTab(tab) {
  const out = { id: tab.id, title: tab.title, type: tab.type };
  if (tab.path != null) out.path = tab.path;
  if (tab.pinned) out.pinned = true;
  if (tab.type === 'graph' && tab.center) out.center = tab.center; // local graph
  if (tab.type === 'webviewer') {
    if (typeof tab.url === 'string' && tab.url) out.url = tab.url;
    if (typeof tab.webMode === 'string' && tab.webMode) out.webMode = tab.webMode;
  }
  return out;
}

function _serializeNode(node) {
  if (node.kind === 'split') {
    return {
      kind: 'split',
      id: node.id,
      direction: node.direction,
      children: node.children.map(_serializeNode),
      sizes: node.sizes,
    };
  }
  return {
    kind: 'leaf',
    id: node.id,
    tabs: node.tabs.map(_serializeTab),
    activeTabId: node.activeTabId,
  };
}

// Mirrors Rust `FloatingWindow` (x, y, width, height, maximized, tree). `tree`
// is a single-leaf subtree (never a split) — a floating window hosts exactly
// one pane. Pure schema only; no window is actually spawned here (EH-0001).
function _serializeFloatingWindow(fw) {
  return {
    x: fw.x,
    y: fw.y,
    width: fw.width,
    height: fw.height,
    maximized: !!fw.maximized,
    tree: _serializeNode(fw.tree),
  };
}

// Sidebar dock state. `views` (sidebar_views.js placement: ordered view ids)
// is optional and only written when present; Rust preserves it through
// SidebarState's #[serde(flatten)] extra. Absent = each view's defaultSide.
function _serializeSidebar(sb, defaultCollapsed) {
  const out = { collapsed: sb ? !!sb.collapsed : defaultCollapsed };
  const views = _sanitizeSidebarViews(sb && sb.views);
  if (views) out.views = views;
  return out;
}

function _sanitizeSidebarViews(raw) {
  if (!Array.isArray(raw)) return null;
  return raw.filter(v => typeof v === 'string' && v.length > 0 && v.length <= 64).slice(0, 64);
}

function serializeWorkspace(workspace) {
  return {
    root: _serializeNode(workspace.root),
    activeLeafId: workspace.activeLeafId,
    leftSidebar: _serializeSidebar(workspace.leftSidebar, false),
    rightSidebar: _serializeSidebar(workspace.rightSidebar, true),
    floatingWindows: Array.isArray(workspace.floatingWindows) ? workspace.floatingWindows.map(_serializeFloatingWindow) : [],
  };
}

function _deserializeTab(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const id = typeof raw.id === 'string' && raw.id ? raw.id : _nextWorkspaceId('tab');
  const type = typeof raw.type === 'string' && raw.type ? raw.type : 'empty';
  const tab = {
    id,
    title: typeof raw.title === 'string' ? raw.title : 'New tab',
    type,
    path: typeof raw.path === 'string' ? raw.path : null,
    pinned: !!raw.pinned,
    dirty: false,
    // null = not read from disk yet. '' would mean an empty file, and a mounted
    // editor or canvas could then save that over the real one.
    content: typeof raw.path === 'string' ? null : '',
  };
  if (type === 'graph' && typeof raw.center === 'string') tab.center = raw.center;
  if (type === 'webviewer') {
    if (typeof raw.url === 'string' && (/^https?:\/\//i.test(raw.url) || raw.url === 'about:blank')) {
      tab.url = raw.url;
      // Restored from `.jasper/workspace.json` (untrusted synced input): do not
      // auto-navigate or fetch until the user explicitly confirms loading.
      if (raw.url !== 'about:blank') tab._restored = true;
    }
    if (['webview', 'reader', 'blank'].includes(raw.webMode)) {
      tab.webMode = raw.webMode;
    }
  }
  return tab;
}

function _deserializeNode(raw) {
  if (!raw || typeof raw !== 'object') return null;
  if (raw.kind === 'split') {
    if (!Array.isArray(raw.children) || raw.children.length === 0) return null;
    const children = raw.children.map(_deserializeNode).filter(Boolean);
    if (children.length === 0) return null;
    const direction = raw.direction === 'vertical' ? 'vertical' : 'horizontal';
    const sizes = Array.isArray(raw.sizes) && raw.sizes.length === children.length
      ? raw.sizes
      : children.map(() => 100 / children.length);
    return {
      kind: 'split',
      id: typeof raw.id === 'string' && raw.id ? raw.id : _nextWorkspaceId('split'),
      direction,
      children,
      sizes,
    };
  }
  // Leaf (or unrecognized kind, defaulted to a leaf so nothing is silently lost).
  const tabs = Array.isArray(raw.tabs) ? raw.tabs.map(_deserializeTab).filter(Boolean) : [];
  const leafTabs = tabs.length ? tabs : [createEmptyTab()];
  const activeTabId = leafTabs.some(t => t.id === raw.activeTabId) ? raw.activeTabId : leafTabs[leafTabs.length - 1].id;
  return {
    kind: 'leaf',
    id: typeof raw.id === 'string' && raw.id ? raw.id : _nextWorkspaceId('leaf'),
    tabs: leafTabs,
    activeTabId,
  };
}

// Tolerant: a malformed entry (bad geometry or unparseable tree) is dropped
// rather than bricking the whole load — mirrors deserializeWorkspace's
// corrupt-input tolerance.
function _deserializeFloatingWindow(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const tree = _deserializeNode(raw.tree);
  if (!tree) return null;
  const num = (v, fallback) => (typeof v === 'number' && Number.isFinite(v) ? v : fallback);
  return {
    x: num(raw.x, 0),
    y: num(raw.y, 0),
    width: num(raw.width, 640),
    height: num(raw.height, 480),
    maximized: !!raw.maximized,
    tree,
  };
}

// Tolerant deserialize: any structurally-wrong or missing input falls back to
// a single fresh empty leaf rather than throwing — a corrupt workspace.json
// should never brick opening a vault.
function deserializeWorkspace(json) {
  const root = json && _deserializeNode(json.root);
  if (!root) return createEmptyWorkspace();
  _claimRestoredIds(root);
  const activeLeafId = findNodeById(root, json.activeLeafId) ? json.activeLeafId : findFirstLeafId(root);
  const collapsed = !!(json.leftSidebar && json.leftSidebar.collapsed);
  // rightSidebar defaults to collapsed:true when the key is ABSENT — matches
  // the Rust side's field-specific serde default (right_sidebar_default) so a
  // legacy workspace.json written before this field existed keeps the new dock
  // closed for existing users. Only an explicit {collapsed:false} opens it.
  const rightCollapsed = json.rightSidebar ? !!json.rightSidebar.collapsed : true;
  // floatingWindows defaults to [] when the key is ABSENT — matches the Rust
  // side's #[serde(default)] so a pre-multi-window workspace.json upgrades
  // with no detached windows spawned.
  const floatingWindows = Array.isArray(json.floatingWindows)
    ? json.floatingWindows.map(_deserializeFloatingWindow).filter(Boolean)
    : [];
  const leftSidebar = { collapsed };
  const rightSidebar = { collapsed: rightCollapsed };
  const leftViews = _sanitizeSidebarViews(json.leftSidebar && json.leftSidebar.views);
  const rightViews = _sanitizeSidebarViews(json.rightSidebar && json.rightSidebar.views);
  if (leftViews) leftSidebar.views = leftViews;
  if (rightViews) rightSidebar.views = rightViews;
  return { root, activeLeafId, leftSidebar, rightSidebar, floatingWindows };
}
