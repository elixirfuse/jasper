/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian.js
   Obsidian API shim: the module returned by `require('obsidian')` inside
   a plugin's main.js.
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
  // Base classes
  Component: window.Component,
  Plugin: window.Plugin,
  App,
  Vault,
  Events,
  MetadataCache: typeof MetadataCache === 'function' ? MetadataCache : undefined,
  // Filesystem types
  TAbstractFile,
  TFile,
  TFolder,
  FileSystemAdapter,
  // Settings UI
  BaseComponent,
  ValueComponent,
  AbstractTextComponent,
  Setting,
  SettingGroup,
  SettingTab,
  PluginSettingTab: SettingTab,
  SettingPage: typeof SettingPage === 'function' ? SettingPage : SettingTab,
  TextComponent,
  SearchComponent,
  TextAreaComponent,
  ToggleComponent,
  DropdownComponent,
  ButtonComponent,
  SliderComponent,
  ColorComponent,
  ExtraButtonComponent,
  MomentFormatComponent,
  ProgressBarComponent,
  DisplayValueComponent: typeof DisplayValueComponent === 'function' ? DisplayValueComponent : undefined,
  // Views
  View,
  ItemView,
  FileView,
  EditableFileView,
  TextFileView,
  MarkdownView,
  Workspace,
  WorkspaceItem,
  WorkspaceParent,
  WorkspaceSplit,
  WorkspaceLeaf,
  // Editor
  Editor: typeof Editor === 'function' ? Editor : class Editor {},
  PopoverSuggest: typeof PopoverSuggest === 'function' ? PopoverSuggest : class PopoverSuggest {},
  AbstractInputSuggest: typeof AbstractInputSuggest === 'function' ? AbstractInputSuggest : class AbstractInputSuggest {},
  EditorSuggest: typeof EditorSuggest === 'function' ? EditorSuggest : class EditorSuggest {},
  get editorInfoField() { return window.JasperEditor?.editorInfoField; },
  get editorViewField() { return window.JasperEditor?.editorViewField; },
  get editorEditorField() { return window.JasperEditor?.editorEditorField; },
  get editorLivePreviewField() { return window.JasperEditor?.editorLivePreviewField; },
  get livePreviewState() { return window.JasperEditor?.editorLivePreviewField; },
  // Modals & Menus
  Modal,
  ConfirmationModal,
  ConfirmationButton,
  FuzzySuggestModal,
  SuggestModal,
  Menu,
  MenuItem,
  Tasks,
  // Markdown & YAML
  MarkdownRenderer,
  MarkdownPreviewRenderer,
  MarkdownRenderChild,
  getFrontMatterInfo,
  parseFrontMatterEntries,
  parseFrontMatterEntry,
  parseFrontMatterStringArray,
  parseFrontMatterAliases,
  parseFrontMatterTags,
  getAllTags,
  parseYaml,
  stringifyYaml,
  parseLinktext,
  getLinkpath,
  stripHeading,
  stripHeadingForLink,
  resolveSubpath,
  htmlToMarkdown: (html) => (
    typeof window.JasperTurndown?.htmlToMarkdown === 'function'
      ? window.JasperTurndown.htmlToMarkdown(String(html ?? ''))
      : String(html ?? '')
  ),
  sanitizeHTMLToDom,
  // Search
  prepareFuzzySearch,
  prepareSimpleSearch,
  fuzzySearch,
  prepareQuery,
  sortSearchResults,
  renderMatches,
  renderResults,
  // Keyboard
  Keymap,
  Scope,
  // Types
  Pos,
  Loc,
  // Misc
  Notice,
  get moment() { return window.moment; },
  // Utility
  apiVersion,
  requireApiVersion,
  normalizePath,
  requestUrl,
  request,
  debounce,
  arrayBufferToBase64,
  base64ToArrayBuffer,
  arrayBufferToHex,
  hexToArrayBuffer,
  getBlobArrayBuffer,
  loadMermaid,
  loadMathJax,
  loadPdfJs,
  loadPrism,
  loadPixi,
  addIcon,
  removeIcon,
  getIcon: getIconElement,
  getIconIds,
  setIcon,
  setTooltip,
  displayTooltip,
  getLanguage,
  Platform: {
    isDesktop: true,
    isDesktopApp: true,
    isMobile: false,
    isMobileApp: false,
    isIosApp: false,
    isAndroidApp: false,
    isPhone: false,
    isTablet: false,
    isMacOS: typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform || ''),
    isWin: typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || ''),
    isLinux: typeof navigator !== 'undefined' && /Linux/i.test(navigator.platform || ''),
    isSafari: typeof navigator !== 'undefined' && /^((?!chrome|android).)*safari/i.test(navigator.userAgent || ''),
  },
};

// More exports are added by hover_popover.js, secret_component.js, math.js and
// the bases_*.js files, which load after this one.
window.__obsidian = obsidian;
window.__obsidianModule = obsidian;

// The module one plugin gets: the same classes, with its requests carrying its
// id. Descriptors are copied so the lazy getters stay lazy.
window.__obsidianModuleFor = (pluginId) => Object.defineProperties({}, {
  ...Object.getOwnPropertyDescriptors(window.__obsidianModule),
  requestUrl: {
    value: (opts) => _withResponseParts(_requestUrlAs(pluginId, opts)),
    enumerable: true, configurable: true, writable: true,
  },
  request: {
    value: async (opts) => (await _requestUrlAs(pluginId, opts)).text,
    enumerable: true, configurable: true, writable: true,
  },
});
