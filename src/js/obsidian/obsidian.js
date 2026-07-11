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
  SettingTab,
  PluginSettingTab: SettingTab,
  TextComponent,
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
  FuzzySuggestModal,
  SuggestModal,
  Menu,
  // Markdown
  MarkdownRenderer,
  MarkdownPreviewRenderer,
  getFrontMatterInfo,
  parseFrontMatterEntries,
  parseFrontMatterAliases,
  htmlToMarkdown: (html) => html,
  // Search
  prepareFuzzySearch,
  sortSearchResults,
  // Keyboard
  Keymap,
  Scope,
  // Types
  Pos,
  Loc,
  // Misc
  Notice,
  WorkspaceLeaf: class WorkspaceLeaf {},
  // Utility
  normalizePath,
  requestUrl,
  request,
  debounce,
  addIcon,
  getIcon,
  setIcon,
  Platform: {
    isDesktop: true,
    isMobile: false,
    isMacOS: typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform || ''),
    isWin: typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || ''),
    isLinux: typeof navigator !== 'undefined' && /Linux/i.test(navigator.platform || ''),
  },
};

// Attach to window so the loader can inject it without a module system.
window.__obsidian = obsidian;

// Also attach as a globally-accessible module map the loader uses.
window.__obsidianModule = obsidian;
