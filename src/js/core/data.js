/* ═══════════════════════════════════════════════════════
   JASPER UI — data.js
   Sample data, command list, settings panel markup, app state,
   DOM helpers. Loaded first; everything below shares these globals.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Vault file tree — populated at startup from the Rust backend ──
// Shape: { type: 'file'|'folder', name, rel_path, depth, open? }
// 'open' is a UI-only expand flag added on load; not persisted.
let VAULT = [];

// Map a backend FileNode ({ kind, name, rel_path, depth }) to the in-memory
// VAULT node shape. `openFolders` is a Set of folder rel_paths to render
// expanded; pass null (or omit) to render every folder collapsed. Single
// source of truth for this transform — it was open-coded at ~6 call sites
// (file_tree, listeners, main) that had to stay in sync with the Rust schema.
function toVaultNode(n, openFolders) {
  return {
    type: n.kind,
    name: n.name,
    rel_path: n.rel_path,
    depth: n.depth,
    open: n.kind === 'folder' ? (openFolders ? openFolders.has(n.rel_path) : false) : undefined,
  };
}

// UI display name for a note/canvas path: basename with the note extension
// stripped ('Notes/Welcome.md' → 'Welcome'). Non-note extensions are kept, so
// an attachment shows its full name. Shared by tab titles and CLI open-file.
function displayName(path) {
  if (!path) return '';
  const base = path.slice(path.lastIndexOf('/') + 1);
  return base.replace(/\.(md|canvas)$/i, '');
}

// ── Commands for command palette ────────────────────────
// Each entry has:
//   label    – display text shown in the palette
//   shortcut – optional keyboard hint shown on the right (a display string; the
//              live value is derived from state.hotkeys at palette-open time via
//              chordToDisplay when a bound chord exists)
//   id       – matches a case in handleAction(); null = not yet implemented
const COMMANDS = [
  { label: 'Create new note',          shortcut: '⌘N',  id: 'create-new-note' },
  { label: 'Open quick switcher',      shortcut: '⌘O',  id: 'open-quick-switcher' },
  { label: 'Open command palette',     shortcut: '⌘P',  id: 'open-command-palette' },
  { label: 'Open settings',            shortcut: '⌘,',  id: 'open-settings' },
  { label: 'Open file from outside the vault…', shortcut: '', id: 'open-external-file' },
  { label: 'Close tab',                shortcut: '⌘W',  id: 'close-tab' },
  { label: 'New tab',                  shortcut: '',    id: 'new-tab' },
  { label: 'Split right',              shortcut: '',    id: 'split-right' },
  { label: 'Split down',               shortcut: '',    id: 'split-down' },
  { label: 'Close pane',               shortcut: '⌘⇧W', id: 'close-pane' },
  { label: 'Toggle Reading view / Editing view', shortcut: '⌘E', id: 'toggle-reading-view' },
  { label: 'Switch to Reading view',   shortcut: '',    id: 'open-reading-view' },
  { label: 'Switch to Editing view',   shortcut: '',    id: 'open-editing-view' },
  { label: 'Switch to Source mode',    shortcut: '',    id: 'open-source-mode' },
  { label: 'Toggle Reading view / Source mode', shortcut: '', id: 'toggle-reading-source' },
  { label: 'Increase font size',       shortcut: '⌘=',  id: 'increase-font-size' },
  { label: 'Decrease font size',       shortcut: '⌘-',  id: 'decrease-font-size' },
  { label: 'Reset font size',          shortcut: '⌘0',  id: 'reset-font-size' },
  { label: 'Merge selected notes…',    shortcut: '',    id: 'merge-selected-notes' },
  { label: 'Toggle left sidebar',      shortcut: '',    id: 'toggle-left-sidebar' },
  { label: 'Toggle right sidebar',     shortcut: '',    id: 'toggle-right-sidebar' },
  { label: 'Open graph view',          shortcut: '',    id: 'open-graph-view' },
  { label: 'Open today\'s daily note', shortcut: '',    id: 'open-daily-note' },
  { label: 'Open current weekly note', shortcut: '',   id: 'open-weekly-note' },
  { label: 'Open current monthly note', shortcut: '',  id: 'open-monthly-note' },
  { label: 'Open current quarterly note', shortcut: '', id: 'open-quarterly-note' },
  { label: 'Open previous periodic note', shortcut: '', id: 'open-prev-periodic-note' },
  { label: 'Open next periodic note', shortcut: '',     id: 'open-next-periodic-note' },
  { label: 'Create new canvas',        shortcut: '',    id: 'create-canvas' },
  { label: 'Export canvas to PNG',     shortcut: '',    id: 'export-canvas-png' },
  { label: 'Search in vault',          shortcut: '⌘⇧F', id: 'search-in-vault' },
  { label: 'Open file recovery',       shortcut: '',    id: 'open-file-recovery' },
  { label: 'Export to PDF',            shortcut: '',    id: null },
  { label: 'Toggle bold',              shortcut: '⌘B',  id: 'toggle-bold' },
  { label: 'Toggle italic',            shortcut: '⌘I',  id: 'toggle-italic' },

  { label: 'Fold all headings',        shortcut: '',    id: null },
  { label: 'Unfold all headings',      shortcut: '',    id: null },
  { label: 'Sort by modified time',    shortcut: '',    id: null },
];

// ── App state ──────────────────────────────────────────
const state = {
  activePanel: 'file-explorer',
  leftPanelOpen: true,
  rightPanelOpen: false,
  settingsOpen: false,
  activeSettingsTab: 'general',
  // Workspace split-tree (EH-0013): panes (leaves), each holding a tab group.
  // Shape: { root: WorkspaceNode, activeLeafId, leftSidebar }. See workspace.js.
  // Replaces the old flat `tabs`/`activeTabId` fields — a tab now lives in
  // whichever leaf's `tabs` array holds it; `getActiveLeaf(state.workspace)`
  // resolves the currently-focused pane.
  workspace: createInitialWorkspace(),
  // Loaded from the Rust backend on startup (EH-0009).
  // Shape mirrors the Rust Settings struct: { vault_path, insider, ... } (global flags).
  settings: null,
  // Per-vault config (EH-0015 §2): the merged appearance+app map for the
  // currently-open vault. Loaded after a vault opens; hot-reloaded by the
  // `vault://config-changed` watcher event. null when no vault is open.
  // Shape: { accent_color: string, font_size: number, delete_mode: string, ... }.
  vaultConfig: null,
  // The 16-hex id of the currently-open vault (from the registry), or null
  // when no vault is open. Set in main.js after api.openVault succeeds. Used
  // as the key for the per-device plugin trust store (api.isPluginTrusted /
  // api.trustPlugin) so consent is scoped per vault, not global.
  activeVaultId: null,
  // Vim keymap toggle (EH-0010). Persisted to localStorage['jasper.vim'].
  vimMode: false,
  // Hotkey registry (EH-0016). Shape: { commandId: [chord, ...] }. Seeded from
  // DEFAULT_HOTKEYS in hotkeys.js at startup, then merged with per-vault
  // overrides from .jasper/hotkeys.json when a vault opens. Hot-reloaded by the
  // `vault://hotkeys-changed` watcher event.
  hotkeys: {},
  // True only in a floating window spawned by open_floating_leaf() (EH-0002):
  // state.workspace holds the single handed-off leaf, not the vault's
  // persisted multi-pane layout. Guards requestSaveWorkspace/flushWorkspaceNow
  // (workspace_persistence.js) so a floating window never clobbers
  // workspace.json with its single-leaf view of the world.
  isFloatingWindow: false,
  // File tree UI state: sort mode ('alpha' | 'alpha-desc') and auto-reveal toggle.
  treeSortMode: 'alpha',
  autoReveal: false,
  // In-memory bookmarks: Set of vault-relative paths. No persistence yet;
  // cleared when the vault is closed.
  bookmarks: new Set(),
};

// ── DOM refs ────────────────────────────────────────────
const $  = id => document.getElementById(id);
const $$ = sel => document.querySelectorAll(sel);
