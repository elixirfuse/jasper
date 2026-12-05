/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian.js
   Obsidian API shim: the module returned by `require('obsidian')` inside
   a plugin's main.js. Mirrors the TS signatures from TODO.md §11's
   collapsed appendix closely enough that plugins written for Obsidian's
   API surface compile/run without modification.

   Classes that are identical to Jasper's (Component, Plugin) are
   re-exported from plugins.js via the global registry (they're already
   attached to `window` so the loader can refer to them directly).

   The `App` singleton provided to each plugin's constructor is wired
   to Jasper's real UI primitives (workspace, commands, file tree, etc.)
   so `addRibbonIcon()` actually renders a ribbon icon and
   `addCommand()` actually registers a command in the hotkey registry.
   ═══════════════════════════════════════════════════════ */

'use strict';

const apiVersion = '1.16.0';

function requireApiVersion(version) {
  if (typeof version !== 'string' || !version.trim()) return false;
  const cur = apiVersion.split('.').map(n => parseInt(n, 10) || 0);
  const req = version.trim().split('.').map(n => parseInt(n, 10) || 0);
  const len = Math.max(cur.length, req.length);
  for (let i = 0; i < len; i++) {
    const c = cur[i] || 0;
    const r = req[i] || 0;
    if (c > r) return true;
    if (c < r) return false;
  }
  return true;
}

class MarkdownRenderChild extends window.Component {
  constructor(containerEl) {
    super();
    this.containerEl = containerEl;
  }
}

const obsidian = {
  // Base classes (referenced via window — plugins.js defines them globally)
  Component: window.Component,
  Plugin: window.Plugin,
  App,
  Vault,
  Events,
  // Filesystem types
  TAbstractFile,
  TFile,
  TFolder,
  FileSystemAdapter,
  // Settings UI
  Setting,
  SettingGroup,
  SettingTab,
  PluginSettingTab: SettingTab,
  TextComponent,
  SearchComponent,
  TextAreaComponent,
  ToggleComponent,
  DropdownComponent,
  ButtonComponent,
  SliderComponent,
  ColorComponent,
  // Views
  MarkdownView: class MarkdownView { getViewType() { return 'markdown'; } },
  ItemView: class ItemView { getViewType() { return 'empty'; } },
  // Modals
  Modal,
  ConfirmationModal,
  ConfirmationButton,
  FuzzySuggestModal,
  SuggestModal,
  Menu,
  // Markdown
  MarkdownRenderer,
  MarkdownPreviewRenderer,
  MarkdownRenderChild,
  getFrontMatterInfo,
  parseFrontMatterEntries,
  parseFrontMatterAliases,
  htmlToMarkdown: (html) => (
    typeof window.JasperTurndown?.htmlToMarkdown === 'function'
      ? window.JasperTurndown.htmlToMarkdown(String(html ?? ''))
      : String(html ?? '')
  ),
  // Search
  prepareFuzzySearch,
  prepareSimpleSearch,
  sortSearchResults,
  // Keyboard
  Keymap,
  Scope,
  // Types
  Pos,
  Loc,
  // Misc
  Notice,
  Workspace,
  WorkspaceLeaf: class WorkspaceLeaf {},
  // Utility
  apiVersion,
  requireApiVersion,
  normalizePath,
  requestUrl,
  request,
  debounce,
  loadMermaid,
  loadPixi,
  addIcon,
  getIcon,
  setIcon,
  Platform: {
    isDesktop: true,
    isDesktopApp: true,
    isMobile: false,
    isMobileApp: false,
    isMacOS: typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform || ''),
    isWin: typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || ''),
    isLinux: typeof navigator !== 'undefined' && /Linux/i.test(navigator.platform || ''),
  },
};

// Attach to window so the loader can inject it without a module system.
window.__obsidian = obsidian;

// Also attach as a globally-accessible module map the loader uses.
window.__obsidianModule = obsidian;
