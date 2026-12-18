# Plugin System & Obsidian Compatibility

How Jasper's plugin system works, how it compares to Obsidian's, what plugins work out of the box, and how Jasper can pull from Obsidian's community plugin marketplace.

> **Provenance.** Everything in the *Obsidian (confirmed)* columns was observed by **static analysis of the shipped Obsidian 1.15.1 macOS bundle** (`/Applications/Obsidian.app/Contents/Resources/obsidian.asar` → `app.js`, SHA-256 `42bf7f34782752f159d63c17ac6bac4ad01dd55709578f9879f76f8295abb2eb`) using REA, supplemented by Obsidian's official 1.13–1.16.0 changelog notes. Nothing was executed at runtime. Evidence IDs (REA session): `ev_bf50c53d…7a2e` (`analyze_javascript_application`) and `ev_1b11b255…7edb` (`extract_artifact`). Items marked **(inferred)** are not directly confirmed. Re-verify against a newer Obsidian build before relying on an undocumented symbol or endpoint.

See [PLUGIN-API.md](./PLUGIN-API.md) for Jasper's complete API reference and known inconsistencies list, and [VAULT.md](./VAULT.md) for vault-level config file and core-plugin ID mappings.

---

## 1. Architecture & Layout at a Glance

| | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| **Runtime** | Electron + Node.js (`main` + renderer) | Tauri v2 webview (`tauri://localhost`, no Node.js) |
| **Plugin directory** | `<vault>/.obsidian/plugins/<id>/` | `<vault>/.jasper/plugins/<id>/` |
| **Plugin files** | `manifest.json`, `main.js`, `styles.css` (optional), `data.json` (optional) | Same (`manifest.json`, `main.js`, `styles.css`, `data.json`) |
| **Community enable-state** | `.obsidian/community-plugins.json` (`string[]`) | `.jasper/community-plugins.json` (`string[]`) |
| **Core enable-state** | `.obsidian/core-plugins.json` (`{ [id]: boolean }`) | `.jasper/core-plugins.json` (`{ [id]: boolean }`) |
| **Execution / trust gate** | Vault-level Restricted Mode (`plugins` toggle in `app.json`) | **Per-device** trust store (`trusted_plugins` + SHA-256 `trusted_plugin_hashes` of `main.js` in global `jasper.json`, keyed by vault id, revoked on uninstall) + `.jasper/community-plugins.json`; both catalog and local-folder installs confirm before trusting, pin `expected_hash` in `trust_plugin`, and keep changed/untrusted rows toggled off with a warning badge and **Re-trust** action; the loader reads `main.js` only through `read_trusted_plugin_main`, which verifies the pinned hash against the exact bytes it returns (no check-then-read race); a plugin folder must equal `manifest.id`; `install_plugin` quarantines pre-existing `data.json` → `data.json.bak` |
| **Code loader** | Electron `plugin-script-root` `<script>` tag or adapter read wrapped in CommonJS `Function`, with `module`/`exports`/`require` | Rust `read_trusted_plugin_main` (10 MB cap, hash-verified) evaluated via indirect `(0, eval)` IIFE with `module`/`exports`/`require`, `Buffer`, `global`, frozen `process` (`env.NODE_ENV = 'production'`), `this === module.exports`, no forced strict mode, `//# sourceURL=jasper-plugin://<id>/main.js` |
| **CSS isolation** | Injects raw `styles.css` `<style>` before `customCss.styleEl` | Injects `styles.css` `<style id="plugin-css-<id>">` before `#app-theme-style`, scrubbed by `_sanitizePluginCss` (decodes escapes, strips `@import` and remote `url(...)`/`image-set(...)`) |
| **SVG sanitization** | Direct DOM / icon rendering | `setIcon()` and `getIcon()` sanitize plugin and bundled Lucide SVG via `DOMPurify` (`USE_PROFILES: { svg: true, svgFilters: true }`) |

---

## 2. Manifest Format & Validation

| Field / Rule | Obsidian 1.15.1 (confirmed) | Jasper (`src-tauri/src/plugins/manifest.rs`) |
|---|---|---|
| `id` | **Required** (`uT()` regex check; rejects `.`, `..`, `__proto__`, trailing `.`, Windows reserved DOS names `CON`/`PRN`/`AUX`/`NUL`/`COM1-9`/`LPT1-9`) | **Required** non-empty string; on install/uninstall, `resolve_plugin_dir` rejects `/`, `\`, `..`, empty, and Windows reserved/ADS/trailing-dot names |
| `name` | **Required** (`typeof name === "string"`) | **Required** non-empty string |
| `version` | Optional / nullable string in `NO()` | Optional (defaults to `""`) |
| `author` | Optional / nullable string in `NO()` | Optional (defaults to `""`) |
| `description` | Optional / nullable string in `NO()` | Optional (defaults to `""`) |
| `minAppVersion` | Checked during marketplace update/version resolution (`versions.json`) | Optional; when present and newer than `apiVersion` the loader logs a warning (does not skip) |
| `isDesktopOnly` | Optional boolean | Optional boolean (`#[serde(default)]`, defaults to `false`) |
| `manifest.dir` | Set at runtime to vault-relative `.obsidian/plugins/<id>` | Set by `list_plugins` to absolute `<vaultRoot>/.jasper/plugins/<id>` |
| Unknown fields | Preserved in JSON object | Preserved via `#[serde(flatten)] extra` |
| Folder name | Folder keyed by id on install | **Must equal `manifest.id`**; mismatched folders are skipped (trust is pinned per id, so a planted folder claiming a trusted id must not load) |
| Size cap | — | `256 KB` (`MAX_MANIFEST_SIZE`), scan capped at `512` folders (`MAX_SCANNED_PLUGINS`) |

**Compatibility note:** Like Obsidian, only `id` and `name` are required, so hand-authored minimal plugins load. Unlike Obsidian, the plugin folder name must equal `manifest.id`.

---

## 3. Module Loader & `require()` Map

Obsidian's loader (`app.js` `zoe` + `_oe`) provides **13 active modules**, **12 deprecated CM6 aliases** (with console warnings), and a **Node.js/Electron fallback** (`ji(p)`) on desktop. Jasper (`src/js/plugins/plugin_loader.js`) provides `'obsidian'`, **11 shared live CodeMirror 6 / Lezer modules**, all **12 deprecated CM6 aliases** (mapped with a once-per-module deprecation warning), **7 pure-JS Node utility polyfills** (`node_polyfills.js`), and a **strictly vault-scoped `fs` / `fs/promises` shim** (`vault_fs_shim.js`).

| Module ID | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `'obsidian'` | Full `MV` export object (160 exports) | `window.__obsidianModule` shim (Tier 1–2 APIs, `moment`, `parseYaml`/`stringifyYaml`, Lucide icons, `Editor`, `EditorSuggest`, `ExtraButtonComponent`, etc.) |
| `@codemirror/view` | Live CodeMirror 6 `EditorView` / `ViewPlugin` / `Decoration` | **Live** `window.JasperEditor.modules['@codemirror/view']` shared with Jasper's editor bundle (+ `PluginField` shim) |
| `@codemirror/state`, `@codemirror/text` | Live CM6 state primitives | **Live** `window.JasperEditor.modules['@codemirror/state']` (`EditorState`, `StateField`, `StateEffect`, `Facet`, `Compartment`, etc.) |
| `@codemirror/language`, `@codemirror/commands`, `@codemirror/autocomplete`, `@codemirror/search`, `@codemirror/lint` | Live CM6 editor packages | **Live** shared instances from `src/vendor/cm-editor.bundle.js` (`cm-plugin-bridge.js`, including `tokenClassNodeProp`) |
| `@lezer/common`, `@lezer/lr`, `@lezer/highlight` | Live Lezer parser/highlight packages | **Live** shared instances from `src/vendor/cm-editor.bundle.js` |
| Deprecated CM6 aliases (12 total: `@codemirror/fold`, `@codemirror/history`, `@codemirror/closebrackets`, etc.) | Mapped in `_oe` with deprecation warning | Mapped in `JasperEditor.deprecatedAliases` with warn-once diagnostic |
| `@codemirror/collab` | Live CM6 collab module | **Not bundled** (throws `require('@codemirror/collab') is not supported`) |
| `path`, `events`, `buffer`, `util`, `url`, `querystring`, minimal `os` (plus `node:` prefixes) | Resolved via Node.js on desktop | Pure-JS browser polyfills (`node_polyfills.js`, POSIX paths, `EventEmitter`, `Buffer`, `util.promisify`/`inherits`/`types`, `URL`, minimal `os.platform()`/`EOL`; zero IPC or OS access) |
| `fs`, `fs/promises` (and `node:fs` / `node:fs/promises`) | Full OS filesystem access | **Vault-scoped async shim** (`vault_fs_shim.js` routed via `app.vault.adapter`); rejects paths outside the vault (`..`, external/Windows paths) with `EACCES` and throws `ENOTSUP` on `readFileSync`/`writeFileSync` |
| `child_process`, `electron`, `net`, `http`, `https`, `tls`, `crypto`, `vm`, native addons | Resolved via Electron/Node on desktop | **Never provided** (throws `require(...) is not supported`; flagged up front in `compat.rs`) |

**Loader lifecycle differences:**
- **CommonJS default unwrapping:** Both Obsidian and Jasper unwrap `exports.default` when present alongside `module.exports = PluginClass`.
- **Load vs CSS order:** Obsidian runs `await plugin.load()` then `await plugin.loadCSS()`; Jasper runs `await instance.loadCSS()` before `await instance.load()` so styles are present before `onload()` builds DOM.
- **Strict mode / `this`:** Jasper does not force `"use strict"` on plugin code (bundles carry their own directive) and binds top-level `this` to `module.exports`.
- **Hot-reload / settings watch:** When a plugin's `data.json` changes on disk, Rust's watcher emits `vault://plugin-data-changed` (echo-suppressed via `recently_written`), which invokes `plugin.onExternalSettingsChange()` and refreshes any open `settingTab.display()`.

---

## 4. API Surface Comparison

Obsidian 1.15.1 exports **160 symbols** from `'obsidian'`. Jasper implements the lifecycle, vault I/O, synchronous metadata mirror, workspace & view hierarchy, interactive modals/menus, settings builders, frontmatter/YAML/date utilities, Lucide icon set, and live CodeMirror 6 editor extensions & `Editor` shim.

### Lifecycle & `Plugin` Methods

| Symbol / Method | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `Component` (`load`, `unload`, `onload`, `onunload`, `addChild`, `removeChild`, `register`, `registerEvent`, `registerDomEvent`, `registerScopeEvent`, `registerInterval`) | Sync `load()`, `Promise.all` if async; LIFO unload | **1:1 match** (LIFO child & event teardown, `Events.offref` + `Scope.unregister` wired) |
| `Plugin.load()` | Awaits `onload()`, then loads `_children` | **1:1 match** |
| `Plugin.loadData()` / `saveData()` | Reads/writes `<manifest.dir>/data.json` via vault adapter | Invokes Rust `read_plugin_data` / `write_plugin_data` (atomic write with echo suppression, 2 MB read cap); external edits fire `onExternalSettingsChange()` |
| `Plugin.addCommand()` / `removeCommand()` | Prefixes `id` (`<plugin>:<id>`) and `name` (`<pluginName>: <name>`) | **Matches** (`id` and `name` prefixed); supports `callback`, `checkCallback`, `editorCallback`, and `editorCheckCallback` (`isCommandAvailable` gates palette visibility); `hotkeys` field is not user-rebound yet |
| `Plugin.addRibbonIcon()` / `addStatusBarItem()` / `addSettingTab()` | Registers UI items + auto-detaches on unload; tracks `this.settingTab` | Ribbon icon is a `button.ribbon-icon` in Jasper's left rail (`#ribbon .ribbon-icons`); bundled Lucide icon ids (2,184 icons + 325 aliases) and `addIcon()` SVGs render through `DOMPurify`, else a letter fallback; status bar & setting tab auto-remove on unload |
| `Plugin.registerMarkdownPostProcessor(fn, sortOrder)` | Registers on `MarkdownPreviewRenderer`, honors `sortOrder`, `ctx.getSectionInfo()`, `ctx.frontmatter`, `ctx.addChild()`, triggers re-render | Runs in reading view & page previews sorted ascending by `sortOrder` (`0` default), provides `ctx.sourcePath`, `ctx.frontmatter`, `ctx.getSectionInfo(el)`, `ctx.addChild(child)` with unload on re-render, and debounced open reading-view re-render |
| `Plugin.registerMarkdownCodeBlockProcessor(lang, handler, sortOrder)` | Passes replacement container `div`, `ctx`, and honors `sortOrder` | Replaces `<pre>` with `div.block-language-<lang>`, `CSS.escape`s `lang` (`c++` works), passes full `ctx` including `getSectionInfo()`, and honors `sortOrder` |
| `Plugin.registerView()`, `registerEditorExtension()`, `registerEditorSuggest()`, `registerHoverLinkSource()`, `registerObsidianProtocolHandler()`, `registerCliHandler()` | Wired to live workspace, CM6 editor, protocol, and CLI | `registerView()` mounts `ItemView` instances in both root leaves (`view_registry.js` `[data-role="view-plugin"]`) and `#right-panel`/`#left-panel` sidebars; `registerEditorExtension()` reconfigures live CM6 instances via `pluginCompartment` and cleans up on unload; `registerEditorSuggest()` drives interactive `EditorSuggest` popovers; protocol/CLI/hover sources tracked with LIFO cleanup |
| `Plugin.registerBasesView()` | `(id, registration)` via `internalPlugins.getEnabledPluginById("bases")` | Same signature; recorded, not rendered |
| `Plugin.registerPropertyType()` | In-memory property type registration without mutating `types.json` (1.16+) | **Matches** (null-prototype `app.metadataTypeManager` with `properties` / `getAllProperties()` + LIFO unload cleanup) |
| `Plugin.registerGlobalFunc()` / `registerInstanceFunc()` | `(fn)` / `(type, fn)` | `(name, fn)` on `window` / `this`; unload restores any prior `window[name]` |
| `Plugin.onUserEnable()` / `onUserDisable()` | Has `onUserEnable()`; no `onUserDisable()` | Has both `onUserEnable()` and `onUserDisable()` (Jasper extension) |

### `App` Subsystems & Utilities

| Area | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `app.vault` | `Events` subclass; `TFile`/`TFolder`/`Vault` CRUD, `getConfig`/`setConfig`, `getResourcePath`, `configDir` (`.obsidian`) | `Events` subclass; routes CRUD to Rust `api.*`, updates sync `MetadataCache` & `TFile.stat`, `trash(file, true)` surfaces OS trash errors, emits `create`/`modify`/`delete`/`rename` from `vault://changed-batch` + `plugin-load`, exposes `getFiles()`, `getConfig`/`setConfig`, static `Vault.recurseChildren`, `FileSystemAdapter` CRUD, `getResourcePath` (`jasper-vault://`), `configDir` `'.jasper'` |
| `app.workspace` | Full split/tabs/leaf/floating tree, `activeLeaf`, `getActiveViewOfType(MarkdownView)`, layout persistence & events | Connected via `workspace_bridge.js` + `views.js`: `getActiveFile()`, `getActiveViewOfType(MarkdownView)` (cached per leaf with live `.file` and `.editor`), `getLeavesOfType()`, `getLeaf()` (`false`/`true`/`'tab'`/`'split'`), `getRightLeaf()`, `getLeftLeaf()`, `iterateRootLeaves()`, `iterateAllLeaves()`, `setActiveLeaf()`, `revealLeaf()`, `detachLeavesOfType()`, `openLinkText()`; emits `file-open`, `active-leaf-change`, `layout-change`, `editor-change`, `file-menu`, `editor-menu`, `property-menu` |
| `app.metadataCache` | Live frontmatter, headings, links, embeds, tags, backlinks, `resolvedLinks` | **Synchronous local mirror** hydrated from Rust `get_vault_metadata_snapshot` on vault open (`js-yaml` `parseYaml` + UTF-16 `PosLoc`/`PosSpan` for `headings`, `links`, `embeds`, `tags`, `sections`, `listItems`, `blocks`, `frontmatterRaw`/`frontmatterPosition`), updated incrementally from `get_file_cached_metadata` on watcher batches and local saves; implements `getCache()`, `getFileCache()`, `getCachedFiles()`, `getFirstLinkpathDest()`, `fileToLinktext()`, `getBacklinksForFile()` (`{ data: Map }`), `resolvedLinks`, `unresolvedLinks`, and `'changed'`/`'resolved'` events |
| `app.fileManager` | `generateMarkdownLink`, `processFrontMatter` (atomic YAML read-modify-write), `createNewNote`, `renameFile`, `trashFile`, `promptForDeletion` | `generateMarkdownLink`, `createNewNote`/`createNewMarkdownFile`, `renameFile`, `trashFile`, `processFrontMatter` (parses via `parseYaml`, mutates, serializes via `stringifyYaml`, removes empty frontmatter), and `promptForDeletion` (wired to Jasper's `#confirm-delete-dialog` / confirm prompt; `Vault.delete` stays programmatic) |
| `app.commands` | Command palette & hotkey execution | Wired (`addCommand`, `removeCommand`, `findCommand`, `listCommands`, `.commands` map getter, `executeCommandById`, `isCommandAvailable` including `editorCallback`/`editorCheckCallback` -> Command Palette & `handleAction`); `hotkeyManager` present (`addDefaultHotkeys` stub) |
| `app.plugins` & `app.internalPlugins` | Full `PluginManager` + core plugin registry | `plugins` / `enabledPlugins` / `getPlugin` facade with live settings toggle reconciliation + `internalPlugins` exposing built-in core plugin states & `daily-notes` options; `loadLocalStorage`/`saveLocalStorage` scoped per vault id |
| `app.setting` | Full settings modal & `SettingTab` / `PluginSettingTab` / `SettingPage` / `Setting` / `SettingGroup` | `addSettingTab`, `removeSettingTab`, `open`, `openTabById`; `SettingPage` alias; `SettingGroup`, `Setting` (`name`/`desc` accept `DocumentFragment`) + 11 components (`Text`, `Search`, `TextArea`, `Toggle`, `Dropdown`, `Button`, `Slider`, `Color`, `ExtraButtonComponent`, `MomentFormatComponent`, `ProgressBarComponent`) |
| `Modal` / `SuggestModal` / `FuzzySuggestModal` / `Notice` / `Menu` | Full modal stack & interactive pickers/menus | `Modal`, `ConfirmationModal` & `ConfirmationButton`, `Notice`, **interactive** `SuggestModal` & `FuzzySuggestModal` (sync/async suggestions, arrow-key/Enter/click selection), `PopoverSuggest`/`AbstractInputSuggest`/`EditorSuggest`, interactive `Menu`/`MenuItem` (renders via `showContextMenu` or interactive `.plugin-menu` fallback) |
| DOM prototype extensions | `HTMLElement.prototype` helpers, `createEl`/`createDiv`, `activeWindow`/`activeDocument`, `on`/`off`, `onNodeInserted` | **Polyfilled** (`src/js/obsidian/dom.js`): full element/node/fragment helpers, `Document.prototype.on`/`off`, `Node.prototype.onNodeInserted`, `String`/`Array.prototype.contains`, globals (`createEl`, `createDiv`, `createSpan`, `createSvg`, `createFragment`, `fish`, `fishAll`, `activeDocument`, `activeWindow`, `sleep`, legacy `CodeMirror`/`CodeMirrorAdapter` shims). Installed lazily when the first community plugin loads; never parses HTML |
| `requestUrl()` / `request()` | Main-process Electron HTTP (`net.request`) | Rust-proxied via `plugin_request_url` (`ureq`, HTTP/HTTPS only, 5 MB cap, 30 s timeout), bypassing CORS while keeping CSP `connect-src` closed |
| `apiVersion` / `requireApiVersion()` | `'1.15.1'` / `'1.16.0'` EA / semver `>=` check | `'1.16.0'` / semver `>=` check |
| Utilities & Search | `moment`, `parseYaml`, `stringifyYaml`, `getAllTags`, `parseFrontMatterTags`, link/buffer/fuzzy helpers, `normalizePath` | Vendored `moment` (2.30.1), `js-yaml` (4.1.0 with prototype-pollution stripping), Lucide icons (1.91.0, DOMPurify-sanitized), `getAllTags`, `parseFrontMatterTags`/`Entry`/`StringArray`/`Aliases`, `parseLinktext`/`getLinkpath`/`stripHeading`/`resolveSubpath`, hex/base64/blob helpers, `prepareFuzzySearch`/`prepareSimpleSearch`/`fuzzySearch`/`prepareQuery`/`renderMatches`/`renderResults`/`sortSearchResults`, `normalizePath` (`/` for empty + NFC), `sanitizeHTMLToDom`, `loadMermaid`, `loadMathJax`, `loadPdfJs`, `loadPrism`, `loadPixi` |
| `Platform` | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isIosApp`, `isAndroidApp`, `isPhone`, `isTablet`, `isMacOS`, `isWin`, `isLinux`, `isSafari` | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isMacOS`, `isWin`, `isLinux`, `isSafari` |
| Security & UI gaps remaining | Electron main-process APIs, OS filesystem outside vault, IPC, command hotkey UI | Intentionally unsupported: `child_process`, `electron`, raw `net`/`http`/`https` servers, sync `fs.readFileSync`/`writeFileSync`, unscoped OS `fs`, `SecretStorage`; per-plugin custom hotkey rebinding UI and `@codemirror/collab` are not implemented |

---

## 5. Default & Compatible Plugins

### Core Plugins (Default Built-ins)

Jasper tracks **32 core plugin IDs** in `CORE_PLUGIN_DEFAULTS` (`src-tauri/src/plugins/state.rs`, persisted in `.jasper/core-plugins.json`):

- **Enabled by default (20):** `backlinks`, `bases`, `bookmarks`, `canvas`, `command-palette`, `daily-notes`, `file-recovery`, `files`, `graph`, `note-composer`, `outgoing-links`, `outline`, `page-preview`, `periodic-notes`, `quick-switcher`, `search`, `sync`, `tags-view`, `templates`, `word-count`.
- **Disabled by default (12):** `audio-recorder`, `footnotes-view`, `format-converter`, `genui`, `properties-view`, `publish`, `random-note`, `slash-commands`, `slides`, `unique-note-creator`, `web-viewer`, `workspaces`.
- **Implementation model:** Unlike community plugins, Jasper's core plugins are **native built-in app features** — they are **not** JS bundles loaded from `.jasper/plugins/` (which ensures an attacker-writable vault cannot shadow a core ID to bypass the per-device consent gate).
- **Pre-bundled community plugins:** **None.** A new Jasper vault has no `.jasper/plugins/` packages until the user installs them.
- **Core ID mapping:** Several core IDs differ from Obsidian's (e.g. `files` vs `file-explorer`, `search` vs `global-search`, `quick-switcher` vs `switcher`). See [VAULT.md](./VAULT.md#core-pluginsjson--different-ids) for the full mapping table.

### Community Plugin Compatibility Matrix

| Plugin Category | Compatibility Today | Why / Limiting Factors |
|---|---|---|
| **Metadata, reading-view, & query plugins** (Reading Time, Dataview, Tasks, Style Settings, Tag Wrangler) | **High** | Sync `MetadataCache` mirror, `app.workspace` leaves/events, `fileManager.processFrontMatter`, `moment`, `parseYaml`/`stringifyYaml`, `DOMPurify`-sanitized Lucide icons, and reading-view `sortOrder` / `getSectionInfo()` / `frontmatter` / `addChild()` are wired. |
| **Settings, modal, & command-palette plugins** (Minimal Theme Settings, NL Dates, QuickAdd, Homepage, Linter) | **High** | `Setting`/`SettingGroup` + all 11 components, interactive `SuggestModal`/`FuzzySuggestModal`/`Menu`, `vault.getConfig`, `internalPlugins`, and `loadLocalStorage` work out of the box. |
| **Editor & CodeMirror 6 plugins** (Outliner, Advanced Tables, Iconize, editor autocompletes) | **High** | Live CM6/Lezer packages (`11` + `12` aliases) share instance identity with Jasper's editor, `registerEditorExtension` updates `pluginCompartment`, and `MarkdownView.editor` + `EditorSuggest` + `editorCallback`/`editorCheckCallback` are active. |
| **Workspace view & Canvas/Board plugins** (Kanban, Excalidraw, Calendar) | **Medium–High** | `registerView()` mounts `ItemView` into root leaves and sidebars with `WorkspaceLeaf`/`FileView`/`TextFileView`; individual plugins that reach directly into Obsidian private DOM classes (e.g. `.app-container`) or custom workspace internals (`viewStateReceivers`) hit partial caveats. |
| **Pure-JS Node utility / vault-`fs` plugins** | **Medium** | `path`, `events`, `buffer`, `util`, `url`, `querystring`, minimal `os.platform()`, and async vault-scoped `fs`/`fs/promises` resolve; `readFileSync`/`writeFileSync` throw `ENOTSUP` and outside-vault paths throw `EACCES`. |
| **Network / Web-clipper plugins** | **Medium** (HTTP via `requestUrl`) | `requestUrl()` proxies HTTP/HTTPS through Rust (`ureq`), bypassing webview CORS while keeping `connect-src` locked down. |
| **Desktop-only Node/Electron plugins** (Obsidian Git, Templater system shell) | **Incompatible** | Jasper runs in a Tauri webview with no `child_process`, `electron`, `http`/`net` servers, or outside-vault filesystem access (by design). |

### Compatibility Corpus (20 Popular Plugins)

Tested headlessly in Playwright against Jasper's real plugin loader (`plugin_loader.js`), CM6 bundle (`cm-editor.bundle.js`), `obsidian` API shims, `MetadataCache`, live `MarkdownView`, Node polyfills, and seeded test vault:

| Plugin ID | Tested Version | Status | Observed Behavior & Notes |
|---|---|---|---|
| `obsidian-reading-time` | 1.1.2 | **Works** | Loads cleanly; renders `"1 min read"` in `.status-bar`, 1 command, 1 setting tab (`display()` OK). |
| `dataview` | 0.5.68 | **Works** | Loads cleanly; registers 3 commands, 1 CM6 extension, 4 post-processors, setting tab; executes `LIST FROM #work` block into rendered `<div class="block-language-dataview"><ul>...`. |
| `obsidian-tasks-plugin` | 8.7.0 | **Works** | Loads cleanly; registers 16 commands, 1 CM6 extension, 2 post-processors; renders `tasks` query block in reading view. (Setting tab opens empty on unseeded settings in harness.) |
| `nldates-obsidian` | 0.6.4 | **Loads** | `onload()` & setting tab pass with 0 errors; registers 8 commands (`moment` date parsing ready). |
| `obsidian-style-settings` | 1.0.9 | **Loads** | `onload()` & setting tab pass with 0 errors; registers 1 command and 1 view (`registerView`). |
| `obsidian-minimal-settings` | 9.0.0 | **Loads** | `onload()` passes with 0 errors (`app.vault.getConfig` wired); registers 51 commands. |
| `table-editor-obsidian` | 0.23.2 | **Loads** | `onload()` & setting tab pass with 0 errors; registers 22 commands, 1 view, and 1 live CM6 extension. |
| `homepage` | 4.6.0 | **Loads** | `onload()` passes with 0 errors (`app.internalPlugins` wired); registers 3 commands. |
| `quickadd` | 2.35.0 | **Loads** | `onload()` passes with 0 errors (`SettingPage` alias wired); registers 7 commands. |
| `tag-wrangler` | 0.6.5 | **Loads** | `onload()` & `onLayoutReady()` pass with 0 errors (`registerHoverLinkSource`, `metadataCache.getCachedFiles()`). |
| `obsidian-linter` | 1.35.0 | **Loads** | `onload()` passes with 0 errors (`CodeMirrorAdapter.commands`, `app.commands.commands`); registers 8 commands and 1 view. |
| `obsidian-icon-folder` | 2.14.7 | **Loads** | `onload()` & setting tab pass with 0 errors (`obsidian.getIcon` SVG element + `tokenClassNodeProp`); registers 1 command, 2 CM6 extensions, 2 post-processors. |
| `obsidian-excalidraw-plugin` | 2.30.0 | **Loads** | `onload()` passes with 0 errors (`hotkeyManager`, `MarkdownRenderer.render`); registers 79 commands, 2 views, 1 CM6 extension, 1 post-processor (`settingTab.display()` hits `querySelectorAll` error on unseeded settings). |
| `obsidian-outliner` | 4.13.1 | **Partial** | `onload()` attaches 11 CM6 extensions and 7 commands (`Leaf.getContainer()` wired); logs non-fatal `Vim adapter not found`. |
| `calendar` (`calendar-beta`) | 2.0.0 | **Partial** | `onload()` registers 3 commands, 1 view, and setting tab (`Vault.recurseChildren`); page error queries Obsidian-specific `.app-container` selector. |
| `obsidian-kanban` | 2.0.51 | **Partial** | `onload()` registers 9 commands, 1 view, and setting tab (`embedByExtension.md.showEditor`, `Scope.keys`); `onunload()` throws on Obsidian internal `viewStateReceivers.remove`. |
| `omnisearch` | 1.32.0 | **Partial** | `onload()` registers 2 commands and setting tab (`vault.getFiles()`) and builds index; catches and logs optional `require('http')` API server unsupported. |
| `periodic-notes` | 0.0.17 | **Unsupported** | Released build throws `Cannot read properties of undefined (reading 'format')` in upstream `v0.0.17` migration path when no legacy config exists. |
| `templater-obsidian` | 2.27.0 | **Untested** | Gets a `child_process` stand-in that loads and throws when called, so shell commands fail and nothing is executed. The compatibility warning stays. Not re-run against the real plugin. |
| `obsidian-git` | 2.44.0 | **Unsupported** | Rejected cleanly by `plugin_loader.js`: `require('child_process') is not supported` (expected control; requires native git subprocess). |

---

## 6. Pulling from Obsidian's Community Plugin Marketplace

### How Obsidian's Marketplace Works (Confirmed in `app.js`)

Obsidian's community plugin directory is a **public, unauthenticated GitHub repository** (`obsidianmd/obsidian-releases`) paired with each plugin author's GitHub Releases. No Obsidian account or API token is required:

| Purpose | URL (confirmed in Obsidian 1.15.1 `app.js`) | Format |
|---|---|---|
| **Plugin directory catalog** | `https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugins.json` | JSON array of `{ id, name, author, description, repo }` |
| **Download counts** | `https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugin-stats.json` | JSON object `{ [pluginId]: { downloads, ... } }` |
| **Deprecation / security blocks** | `https://raw.githubusercontent.com/obsidianmd/obsidian-releases/HEAD/community-plugin-deprecation.json` | JSON map of deprecated/blocked plugin IDs and versions (`kc(id, version)`) |
| **Version compatibility table** | `https://raw.githubusercontent.com/<repo>/HEAD/versions.json` | JSON map `{ "<pluginVersion>": "<minAppVersion>" }` |
| **Release artifacts** | `https://github.com/<repo>/releases/download/<version>/manifest.json`<br>`https://github.com/<repo>/releases/download/<version>/main.js`<br>`https://github.com/<repo>/releases/download/<version>/styles.css` | `manifest.json` + `main.js` required; `styles.css` optional (404 ignored) |

### Jasper's Catalog Install (implemented)

Settings > Community plugins > **Browse** and **Check for updates** use Obsidian's registry directly. Every fetch happens in Rust (`src-tauri/src/plugin_catalog.rs`, `commands/plugin_catalog.rs`) and only when the user acts. Nothing runs in the background, and the webview CSP `connect-src` stays closed.

| Step | What Jasper does |
|---|---|
| Network policy | HTTPS only; `ALLOWED_HOSTS` = `raw.githubusercontent.com`, `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`; ureq redirects disabled and every hop re-checked; no credentials or custom ports |
| Size caps | catalog 16 MB, `manifest.json` 256 KB, `main.js` 32 MB, `styles.css` 8 MB, kill-lists 2 MB |
| Catalog | `plugin_catalog_list`: `community-plugins.json`, cached 15 min; entries with an invalid id/repo are dropped and display fields clipped |
| Install / update | `plugin_catalog_install(id, repo)`: `repo` must be the one the registry lists for `id`. It reads `<repo>/HEAD/manifest.json` for the version, refuses a version on the **deprecation list**, then downloads `manifest.json`, `main.js` and optional `styles.css` from that release tag. The release manifest's id and version must match. The files are staged in the app cache dir, then installed through `install_plugin_from_dir` (atomic swap, `data.json` quarantine) |
| Compat hint | The same call returns `compat: { desktop_only, unsupported_modules }`. It comes from a substring scan of `main.js` for literal `require("x")` calls that `plugin_loader.js` cannot satisfy (`fs`, `electron`, `@codemirror/search`, ...), plus `manifest.isDesktopOnly`. It is a heuristic: a guarded require may never run, and a computed one goes unseen |
| Consent | Install confirms first (name, author, repo). If `compat` is not clean, a second confirm warns before anything executes. Declining a fresh install uninstalls it; declining an update leaves the new files untrusted, so the plugin stays off. Accepting calls `trust_plugin`, which pins the SHA-256 of the new `main.js`, then enables the plugin |
| Updates | `plugin_catalog_check_updates`: installed plugins the catalog lists whose repo manifest declares a newer, non-deprecated version |
| Kill-lists | `plugin_catalog_flagged` runs with Check for updates. It flags installed plugins whose **exact installed version** is in `community-plugin-deprecation.json` (`{ id: [versions] }`), or whose id is in `community-plugins-removed.json` (`[{ id, name, reason }]`), showing the registry's reason. Nothing is disabled automatically: most removals are archived repos, and the user decides. A removed plugin cannot be newly installed anyway, because install requires a catalog listing |

Live check of the real endpoints: `cargo test -p jasper --lib plugin_catalog -- --ignored`.

### Security Model vs Obsidian

| Control | Obsidian | Jasper |
|---|---|---|
| Code signing of plugins | None | None (neither app has an author key infrastructure; GitHub release assets are unsigned) |
| Review | Manual review once, when a plugin is first added to `obsidian-releases`; updates are not re-reviewed | Relies on the same registry; no review of its own |
| Integrity of downloads | HTTPS from GitHub; no hash check (inferred, not observed in `app.js`) | HTTPS with a host allowlist and size caps; id/version cross-checks against the registry and release manifest |
| Pinning after install | None: a changed `main.js` (update, sync, tampering) just runs | Per-device TOFU SHA-256 of `main.js`; a changed file stops loading until the user re-trusts it |
| Execution gate | Vault-level Restricted Mode, stored in the vault (so it syncs) | Per-device trust store outside the vault, keyed by vault id; a synced `community-plugins.json` cannot enable code |
| Deprecated versions | `community-plugin-deprecation.json` consulted (`kc(id, version)` in `app.js`) | Refused on install/update; installed ones flagged |
| Removed plugins | `community-plugins-removed.json` is published; app use not confirmed | Not installable (not in catalog); installed ones flagged with the reason |
| Runtime privilege | Full Node.js + Electron (filesystem, processes, network) | Webview only, no Node.js; but full Tauri IPC and the app origin |
| Sandboxing | None | None. Plugins share the app origin and can call any IPC command the frontend can. Isolating them (iframe or worker plus a message bridge) would be a redesign, not a patch |

Takeaway: a malicious plugin is game over in both apps. Jasper narrows the window: no Node, no silent code swaps after trust, and no sync-delivered enablement. What remains is the trust decision itself. The next meaningful step would be plugin isolation from IPC.
