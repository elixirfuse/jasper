# Plugin System & Obsidian Compatibility

How Jasper's plugin system works, how it compares to Obsidian's, what plugins work out of the box, and how Jasper can pull from Obsidian's community plugin marketplace.

> **Provenance.** Everything in the *Obsidian (confirmed)* columns was observed by **static analysis of the shipped Obsidian 1.15.1 macOS bundle** (`/Applications/Obsidian.app/Contents/Resources/obsidian.asar` → `app.js`, SHA-256 `42bf7f34782752f159d63c17ac6bac4ad01dd55709578f9879f76f8295abb2eb`) using REA, supplemented by Obsidian's official 1.13–1.16.0 changelog notes. Nothing was executed at runtime. Evidence IDs (REA session): `ev_bf50c53d…7a2e` (`analyze_javascript_application`) and `ev_1b11b255…7edb` (`extract_artifact`). Items marked **(inferred)** are not directly confirmed. Re-verify against a newer Obsidian build before relying on an undocumented symbol or endpoint.

See [PLUGIN_PERMISSIONS.md](./PLUGIN_PERMISSIONS.md) for what plugins may do and who decides, [PLUGIN-API.md](./PLUGIN-API.md) for Jasper's complete API reference and known inconsistencies list, and [VAULT.md](./VAULT.md) for vault-level config file and core-plugin ID mappings.

---

## 1. Architecture & Layout at a Glance

| | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| **Runtime** | Electron + Node.js (`main` + renderer) | Tauri v2 webview (`tauri://localhost`, no Node.js) |
| **Plugin directory** | `<vault>/.obsidian/plugins/<id>/` | `<vault>/.jasper/plugins/<id>/` |
| **Plugin files** | `manifest.json`, `main.js`, `styles.css` (optional), `data.json` (optional) | Same (`manifest.json`, `main.js`, `styles.css`, `data.json`) |
| **Community enable-state** | `.obsidian/community-plugins.json` (`string[]`) | `.jasper/community-plugins.json` (`string[]`) |
| **Core enable-state** | `.obsidian/core-plugins.json` (`{ [id]: boolean }`) | `.jasper/core-plugins.json` (`{ [id]: boolean }`) |
| **Execution / trust gate** | Vault-level Restricted Mode (`plugins` toggle in `app.json`) | **Restricted Mode** by default, then per-device approval (`approved_plugins` + SHA-256 `trusted_plugin_hashes` of `main.js` + `trusted_plugin_permissions` digest of the declared runtime and permissions in global `jasper.json`, keyed by vault id, revoked on disable or uninstall) + `.jasper/community-plugins.json`; `trust_plugin` asks in a native dialog that page script cannot click, pins the reviewed `expected_hash`, and Settings keeps changed/untrusted rows toggled off with a warning badge and **Re-trust** action; the loader gets `main.js` only through `prepare_trusted_plugin`, which verifies the pin against exactly the code it then serves and the manifest it returns (no check-then-read race); a plugin folder must equal `manifest.id`; `install_plugin` quarantines pre-existing `data.json` → `data.json.bak` |
| **Code loader** | Electron `plugin-script-root` `<script>` tag or adapter read wrapped in CommonJS `Function`, with `module`/`exports`/`require` | Rust `prepare_trusted_plugin` (hash-verified) serves the code once as a `<script>` from `jasper-plugin://` (no `eval`), wrapped in a function with `module`/`exports`/`require`, `Buffer`, `global`, frozen `process` (`env.NODE_ENV = 'production'`), `this === module.exports`, no forced strict mode |
| **CSS isolation** | Injects raw `styles.css` `<style>` before `customCss.styleEl` | Injects `styles.css` `<style id="plugin-css-<id>">` before `#app-theme-style`, scrubbed by `_sanitizePluginCss` (removes `@import` and remote `url(...)`/`image-set(...)`, however they are escaped; the rest is kept as written) |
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

Obsidian's loader (`app.js` `zoe` + `_oe`) provides **13 active modules**, **12 deprecated CM6 aliases** (with console warnings), and a **Node.js/Electron fallback** (`ji(p)`) on desktop. Jasper (`src/js/plugins/plugin_loader.js`) provides `'obsidian'`, **11 shared live CodeMirror 6 / Lezer modules**, all **12 deprecated CM6 aliases** (mapped with a once-per-module deprecation warning), **7 pure-JS Node utility polyfills** (`node_polyfills.js`), a **restricted `crypto`** (`node_crypto.js`), and a **strictly vault-scoped `fs` / `fs/promises` shim** (`vault_fs_shim.js`).

| Module ID | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `'obsidian'` | Full `MV` export object (160 exports) | `window.__obsidianModule` shim (Tier 1–2 APIs, `moment`, `parseYaml`/`stringifyYaml`, Lucide icons, `Editor`, `EditorSuggest`, `ExtraButtonComponent`, etc.) |
| `@codemirror/view` | Live CodeMirror 6 `EditorView` / `ViewPlugin` / `Decoration` | **Live** `window.JasperEditor.modules['@codemirror/view']` shared with Jasper's editor bundle (+ `PluginField` shim) |
| `@codemirror/state`, `@codemirror/text` | Live CM6 state primitives | **Live** `window.JasperEditor.modules['@codemirror/state']` (`EditorState`, `StateField`, `StateEffect`, `Facet`, `Compartment`, etc.) |
| `@codemirror/language`, `@codemirror/commands`, `@codemirror/autocomplete`, `@codemirror/search`, `@codemirror/lint` | Live CM6 editor packages | **Live** shared instances from `src/vendor/cm-editor.bundle.js` (`cm-plugin-bridge.js`, including `tokenClassNodeProp`) |
| `@lezer/common`, `@lezer/lr`, `@lezer/highlight` | Live Lezer parser/highlight packages | **Live** shared instances from `src/vendor/cm-editor.bundle.js` |
| Deprecated CM6 aliases (12 total: `@codemirror/fold`, `@codemirror/history`, `@codemirror/closebrackets`, etc.) | Mapped in `_oe` with deprecation warning | Mapped in `JasperEditor.deprecatedAliases` with warn-once diagnostic |
| `@codemirror/collab` | Live CM6 collab module | **Not bundled** (throws `require('@codemirror/collab') is not supported`) |
| `path`, `events`, `buffer`, `util`, `url`, `querystring`, `string_decoder`, `stream`, minimal `os.platform()`/`EOL` (plus `node:` prefixes) | Resolved via Node.js on desktop | Pure-JS browser polyfills (`node_polyfills.js`, `node_events.js`, `node_stream.js`: `Readable`/`Writable`/`Duplex`/`Transform`/`PassThrough`/`pipeline`/`finished`; zero IPC or OS access) |
| `zlib` (and `node:zlib`) | Node's native zlib | Bounded async & streaming shim (`node_zlib.js`) over Web `CompressionStream` / `DecompressionStream` (`gzip`, `deflate`, `deflate-raw`, `unzip`; 32 MiB default / 64 MiB hard output cap). Sync and brotli throw `ERR_NOT_SUPPORTED` |
| `fs`, `fs/promises` (and `node:fs` / `node:fs/promises`) | Full OS filesystem access | **Vault-scoped async shim** (`vault_fs_shim.js` routed via `app.vault.adapter`); rejects paths outside the vault (`..`, external/Windows paths) with `EACCES` and throws `ENOTSUP` on `readFileSync`/`writeFileSync`. Outside-vault files use native-picker capability handles (`jasper.fs.pickFile`/`pickDirectory`) |
| `crypto` (and `node:crypto`) | Node's OpenSSL-backed module | **Web-Crypto-equivalent subset** (`node_crypto.js`): `randomBytes`, `randomFillSync`, `randomUUID`, `getRandomValues`, `webcrypto`/`subtle` (the page's own), `timingSafeEqual`, `getHashes`, `createHash` and RFC 2104 `createHmac` for `md5`/`sha1`/`sha256`/`sha384`/`sha512` (pure JS, sync `update`/`digest`). Ciphers, signing, key objects, KDFs and Diffie-Hellman throw `ERR_NOT_SUPPORTED`. See SECURITY.md §9 |
| `http`, `https` (and `node:` prefixes) | Node's full HTTP client/server | **Client-only streaming shim** (`node_http.js`) routed through Rust `plugin_request_url_stream` / `GateResolver` (same local/LAN prompts, global blocks, redirect checks; 32 MiB stream cap). `createServer` throws `ERR_NOT_SUPPORTED`; stays flagged in `compat.rs` |
| `child_process` (and `node:child_process`) | Unrestricted process spawning | **Capability-gated async runner** (`node_child_process.js` + `plugin_exec.rs`): `spawn`/`execFile`/`exec` go through Rust native Level 3/4 dialogs, outside-vault canonical binary resolution, vault-confined `cwd`, allowlisted env, and process-group kill. Sync forms & `fork` throw `ERR_NOT_SUPPORTED`; stays flagged in `compat.rs` |
| `electron` | Full Electron renderer API | **Narrow safe subset** (`node_standins.js::__jasperSafeElectron`): `shell.openExternal` (http/https only via Rust `nav_policy`), `clipboard.readText`/`writeText`, inert `ipcRenderer` (copilot) or throwing (others). `remote`, `webFrame`, `app`, `dialog` absent; stays flagged in `compat.rs` |
| `jasper` | N/A | First-class Jasper-native async API (`jasper_api.js`, also `app.jasper`) with optional isolated Web Worker runtime (`worker_host.js`, `manifest.jasper.runtime === "worker"`) |
| `net`, `tls`, `vm`, `original-fs`, native addons | Resolved via Electron/Node on desktop | **Never provided** (throws `require(...) is not supported`; flagged up front in `compat.rs`) |
| Global `window.require` | Electron's Node `require`, on `window` | **Only while `main.js` first runs**, and then it is that plugin's own `require` above (same module map, nothing more). `_runPluginFactory` restores the previous value (normally none) in a `finally`, so it is gone afterwards, even when the code throws, and no later code or plugin can reach it. A top-level call such as Importer 3.2.0's `window.require("node:original-fs")` (right after its `node:crypto`, which now loads) therefore fails with the translated "needs the Node.js module" message. QuickAdd, Templater, TaskNotes, Smart Connections and Editing Toolbar call it later, behind a feature test, so they see nothing and degrade. `compat.rs` reports `window.require` before install |

**Loader lifecycle differences:**
- **Load failures are shown:** a module Jasper refuses throws an error carrying `code: 'JASPER_UNSUPPORTED_MODULE'` and `module`; any eval or `onload` failure is recorded per plugin and shown in Settings → Community plugins, with one notice per load run (Obsidian shows a notice per plugin).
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
| `Plugin.registerBasesView()` | `(id, registration)` via `internalPlugins.getEnabledPluginById("bases")` | Same signature; drawn in `.base` tabs ([limits](PLUGIN-API.md#registerbasesviewviewid-registration)) |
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
| `requestUrl()` / `request()` | Main-process Electron HTTP (`net.request`) | Rust-proxied via `plugin_request_url` (`ureq`, HTTP/HTTPS only, 5 MB cap, 30 s timeout), bypassing CORS while keeping CSP `connect-src` closed. Addresses are listed and blockable in Settings; local ones ask first ([PLUGIN_PERMISSIONS.md](PLUGIN_PERMISSIONS.md)) |
| `apiVersion` / `requireApiVersion()` | `'1.15.1'` / `'1.16.0'` EA / semver `>=` check | `'1.16.0'` / semver `>=` check |
| Utilities & Search | `moment`, `parseYaml`, `stringifyYaml`, `getAllTags`, `parseFrontMatterTags`, link/buffer/fuzzy helpers, `normalizePath` | Vendored `moment` (2.30.1), `js-yaml` (4.1.0 with prototype-pollution stripping), Lucide icons (1.91.0, DOMPurify-sanitized), `getAllTags`, `parseFrontMatterTags`/`Entry`/`StringArray`/`Aliases`, `parseLinktext`/`getLinkpath`/`stripHeading`/`resolveSubpath`, hex/base64/blob helpers, `prepareFuzzySearch`/`prepareSimpleSearch`/`fuzzySearch`/`prepareQuery`/`renderMatches`/`renderResults`/`sortSearchResults`, `normalizePath` (`/` for empty + NFC), `sanitizeHTMLToDom`, `loadMermaid`, `loadMathJax`, `loadPdfJs`, `loadPrism`, `loadPixi` |
| `Platform` | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isIosApp`, `isAndroidApp`, `isPhone`, `isTablet`, `isMacOS`, `isWin`, `isLinux`, `isSafari` | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isMacOS`, `isWin`, `isLinux`, `isSafari` |
| Security & UI gaps remaining | Electron main-process APIs, OS filesystem outside vault, IPC, command hotkey UI | Intentionally unsupported: `child_process`, `electron`, raw `net`/`http`/`https` servers, sync `fs.readFileSync`/`writeFileSync`, unscoped OS `fs`; per-plugin custom hotkey rebinding UI and `@codemirror/collab` are not implemented |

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
| **Desktop-only Node/Electron plugins** (Obsidian Git, Claudian, Templater system shell) | **Low** | Programs start only through the permission-gated async `child_process`; `electron`, `net`, listening servers and sync file reads stay refused. Obsidian Git commits, without its own password prompt (see the corpus). Templater still gets a `child_process` stand-in that throws. |

### Compatibility Corpus (Top 25 Community Plugins)

**Baseline: 2026-12-18, commit `40aafd3`.** A live run, not a headless one: a debug app bundle (real WKWebView, real Rust backend) with a throwaway vault, all 25 plugins plus a probe plugin enabled together. The probe records console errors, page errors, rejections and Notices per plugin, opens every settings tab in the real settings modal, every registered view, and 8 fixture notes in editing and reading view (see [How to re-run](#how-to-re-run-the-corpus)).

- **Selection:** the 25 most downloaded plugins in Obsidian's `community-plugin-stats.json`.
- **Version rule:** the version named in each repo's HEAD `manifest.json`, which is what Obsidian (and Jasper's catalog) installs, not the GitHub "latest release". They differ: Calendar's latest GitHub release is a 2.0.0 beta whose manifest id is `calendar-beta`, while Obsidian installs 1.5.10.
- **Load order** is alphabetical by id; one plugin throwing in `onload` does not stop the others.

Totals at baseline: **19/25 load, 6 fully work**. After the fixes (same day, branch `plugin-compat-top25`, same live setup): **22/25 load**. Git and Claudian are refused by design; Importer needs a Node module Jasper does not provide. In **Post-fix**, "Works" means its main feature was used or seen on screen in the running app; "Loads" means it starts without errors and its settings and views open, with what was not tried named.

**Re-run: 2026-12-23, commit `e54859d`.** Same live setup, same 25 plugins (two pairs swapped rank), five of them at newer versions, all settings reset to first run. **23/25 load.** This time the main feature of each plugin was driven too, which the earlier runs mostly left as "not tried". Result: 16 work, 3 partly work, 2 load but were not tested further (Copilot, Remotely Save), 2 load but their main feature fails (Git, Homepage), 2 do not load (Claudian, Importer). In the last column, "Works" means the feature did its job in the running app.

The run found these gaps, all fixed the same day and checked again in a new build of the app (the last column shows the result after the fixes, which moves Templater, Iconize and Homepage to "works" and Git to "partly works": 19 work, 2 partly work):

| Was missing | Effect | Now |
|---|---|---|
| `workspace.getLayout()` / `changeLayout()`, `app.runOpeningBehavior()` | Homepage could not open its page, by command or at launch | `obsidian/workspace_layout.js`. `changeLayout()` saves the notes it closes and asks before dropping text it cannot save. `runOpeningBehavior()` runs once per vault opened, not when a launch link or file is opened |
| `vault.getAvailablePath()` | Templater could not create a note from a template | `obsidian/files.js` |
| `file-explorer` leaf | Iconize's icons were gone after a restart | `obsidian/file_explorer.js`: one leaf, with `fileItems` and `revealInFolder()`. What plugins add to a row survives a redraw and a rename |
| `leftSplit` / `rightSplit` `.toggle()`, `.expand()`, `.collapse()` | Smart Connections' open command did nothing with the right sidebar closed | `obsidian/app.js` |
| `global.Buffer` while a plugin loads | Git stopped with `A.concat` of undefined | `plugins/plugin_loader.js`, during the load only |
| A listening server for Git's password prompt | Git never became ready | Still refused. Git gets an empty `SSH_ASKPASS` (`plugins/node_standins.js`), so it relies on the credential helper or SSH agent |
| Note styles for `markdown-preview-view` / `markdown-rendered` in plugin views | Pages such as Smart Connections' release notes had no side margins or paragraph spacing | They share the reading view's rules (`styles/layout.css`, `styles/plugins.css`) |

Left out on purpose: `os.userInfo()`. Git uses it to find your shell, then runs that shell to import its environment. Running a shell is full access, so Jasper gives it neither, and hands Git its settings with **Import shell environment** off (`node_standins.js::_PLUGIN_FIXED_SETTINGS`). Until 2026-12-24 Git showed "userInfo is not a function ... Using Obsidian's inherited environment" at every launch instead. It used the inherited environment then too. "Cannot find a Git repository" is Git's normal message for a vault that is not in one.

The first re-run's lesson for the next one: look at screenshots. The probe counts DOM nodes, so Excalidraw passed two sweeps with a drawing area 0 px tall.

| # | Plugin (`id`) | Version | Loaded at baseline | Baseline 2026-12-18 | Post-fix 2026-12-18 | Re-run 2026-12-23 |
|---|---|---|---|---|---|---|
| 1 | Excalidraw (`obsidian-excalidraw-plugin`) | 2.30.1 | yes | **Broken**: cannot create a drawing (`vault.getAbstractFileByPathInsensitive` missing) | **Works**: creates and reopens drawings; toolbar and canvas fill the pane | **Works**: created a drawing, added a shape and text through its script API, saved, reopened after a restart |
| 2 | Templater (`templater-obsidian`) | 2.27.0 | yes | **Partial**: settings render; layout-ready init throws (ribbon actions, `internalPlugins.getEnabledPluginById`). Gets a `child_process` stand-in that throws when called, so shell commands never run | **Works**: settings; `tp.date` and `tp.file` commands run on a note. `child_process` stays a stand-in that throws | **Works** after the fix: inserts a template, and creates a note from one |
| 3 | Dataview (`dataview`) | 0.5.68 | yes | **Partial**: LIST by tag and inline queries work; any `FROM "folder"` query returns nothing | **Works**: `FROM "folder"` lists and tables, inline queries in both views, refresh after a cold start. An inline query in the note restored at launch stays raw until the caret moves (Dataview skips it while its index loads) | **Works**: `LIST`, `TABLE`, inline and, once enabled, `dataviewjs`, in both views |
| 4 | Tasks (`obsidian-tasks-plugin`) | 8.7.0, now 8.8.0 | yes | **Broken display**: cache warm (9 tasks), but a `tasks` block renders an empty div; settings fine | **Works**: `tasks` blocks render in both views; settings | **Works**: a `tasks` block lists every open task |
| 5 | Copilot (`copilot`) | 4.2.0 | no | `onload` throws `n[D5n]` (not diagnosed) | **Loads**: 25 commands, chat and settings. Not tried: a real conversation with a provider key. Local agents (Claude Code, Codex) need processes and stay refused; its diff and plan views are empty until a chat fills them | **Loads**: chat view and settings. A conversation needs a provider key, not tried |
| 6 | Git (`obsidian-git`) | 2.45.0 | no | **Refused by design**: `require('child_process')` | **Refused by design** (`child_process`), and Settings says so | **Partial** after the fixes: becomes ready and committed files in a test repository, after the permission dialog. Push and pull not tried; no password prompt |
| 7 | Advanced Tables (`table-editor-obsidian`) | 0.23.2 | yes | **Works** (toolbar view, settings, table widget) | **Works** | **Works**: formatted a table |
| 8 | Calendar (`calendar`) | 1.5.10 | yes | **Partial**: view renders; settings stop after row 1 (`window._bundledLocaleWeekSpec` missing) | **Works**: view and all 5 settings rows | **Works**: clicking a day created its daily note |
| 9 | Claudian (`realclaudian`) | 2.3.61, now 2.3.64 | no | **Refused by design** (desktop-only, drives the Claude CLI as a subprocess). Baseline died earlier, at eval, on the missing static `events.setMaxListeners` | **Refused by design** (`child_process`) | **Does not load**: `net` is refused |
| 10 | TaskNotes (`tasknotes`) | 5.2.0 | no | `app.secretStorage` missing | **Loads**: settings, Pomodoro and release-notes views. Task create and edit not tried | **Works**: created a task note and marked it done |
| 11 | Style Settings (`obsidian-style-settings`) | 1.0.9 | yes | **Works** ("No style settings found" is correct with no theme) | **Works** | **Works**: lists Notebook Navigator's 168 settings; changing one writes its CSS variable |
| 12 | Kanban (`obsidian-kanban`) | 2.0.51 | yes | **Broken**: board blank (`workspace.editorSuggest.suggests` missing, then a Preact ref crash); settings blank (`t.enabled`) | **Works**: board renders with its lanes and cards; settings. Drag and drop not tried | **Works**: added a card in the board, saved to the note. Drag and drop not tried |
| 13 | QuickAdd (`quickadd`) | 2.35.1, now 2.37.0 | yes | **Partial**: settings migration fails on load (Notice shown) | **Loads**: settings and commands, no migration error. Running a choice not tried | **Works**: a capture choice created and filled its note |
| 14 | Remotely Save (`remotely-save`) | 0.5.25 | yes | **Works** (settings 112 rows); first-run modal buttons render as plain text | **Loads**: settings. No real remote tried | **Loads**: settings. No real remote tried |
| 15 | Editing Toolbar (`editing-toolbar`) | 4.1.16 | yes | **Broken display**: no toolbar mounted in the editor (`positionStyle: top`), only a status bar item | **Works**: toolbar mounts above the editor | **Works**: the Bold button toggles bold on the selection |
| 16 | Iconize (`obsidian-icon-folder`) | 2.14.7 | no | `onload` rejects with a raw `{code:"Io", "No such file or directory"}` (path not diagnosed) | **Loads**: settings. Assigning an icon not tried | **Works** after the fix: icons stay after a restart, a folder toggle and a rename |
| 17 | Omnisearch (`omnisearch`) | 1.32.0 | yes | **Works**; its optional HTTP API server is refused (expected) | **Works**: search API returns the right note | **Works**: search API returns the right note |
| 18 | Importer (`obsidian-importer`) | 3.2.0 | no | Eval fails on Electron's global `window.require("node:crypto")`. Jasper has a native importer | **Refused**: needs `node:original-fs`. Use Jasper's own importer | **Does not load**: `node:original-fs` is refused. Use Jasper's own importer |
| 19 | Minimal Settings (`obsidian-minimal-settings`) | 9.0.0 | yes | **Partial**: settings throw (`app.plugins.manifests` missing) | **Loads**: settings, 51 commands | **Works**: the focus-mode command switches its class. Not tried with the Minimal theme |
| 20 | Outliner (`obsidian-outliner`) | 4.16.6, now 4.17.0 | yes | **Works** (indent guides, 11 CM6 extensions) | **Loads**: settings, 7 commands. List editing not retried | **Works**: move, indent and outdent carry the sub-items along |
| 21 | Homepage (`homepage`) | 4.6.0, now 4.6.1 | yes | **Partial**: settings throw (`setErrorMessage` missing on a `Setting`) | **Loads**: settings. Opening the homepage at launch not tried | **Works** after the fix: opens the homepage at launch and by command, keeping or replacing the open notes |
| 22 | Linter (`obsidian-linter`) | 1.35.0 | yes | **Works** (settings 28 rows, diff view) | **Loads**: settings, diff view. A lint run not tried | **Works**: fixed a messy note with five rules on |
| 23 | Smart Connections (`smart-connections`) | 4.7.2 | no | `onload`: "Attempted to assign to readonly property" in its settings-tab constructor (likely getter-only `SettingTab.id`/`name`) | **Partial**: settings, views and index load. Its built-in embedding model does not: it is code fetched from a CDN, which the CSP blocks on purpose. Other model providers not tried | **Partial**: settings, views and index; its open command now opens the right sidebar. The embedding model was still blocked, and its graph too ("Unable to render graph": both come from a CDN). **Since 2026-12-24** both ship with Jasper: the default model (`TaylorAI/bge-micro-v2`, English, on the CPU) and d3. Related notes and the graph work, offline. Its vectors are binary files in the hidden `.smart-env` folder, which Jasper refused to create before. Choosing another local model fails with an error naming the included one; notes under about 200 characters get no vector (the plugin's own limit) |
| 24 | Notebook Navigator (`notebook-navigator`) | 3.6.2 | yes | **Broken**: main view blank; IndexedDB init fails (`app.appId` undefined); settings throw (`s.addClass`) | **Works**: folders, tags, note list and calendar fill the pane | **Works**: folders, tags and a folder's notes |
| 25 | Recent Files (`recent-files-obsidian`) | 1.7.10 | yes | **Partial**: view mounts but stays empty after opening 8 notes | **Works**: lists opened notes | **Works**: lists opened notes |

Before 2026-12-18 a plugin that failed to load only logged to the console: its Settings row still looked enabled and healthy. Now the loader records the first line of the error per plugin (`window._pluginLoadError(id)`), Settings → Community plugins shows it under the plugin, a module Jasper refuses is named ("it needs the Node.js module `child_process`"), and one notice per load run lists the plugins that failed.

**API version.** Jasper reports `apiVersion` `1.16.0` (Obsidian 1.15.1's early-access number). Every corpus plugin's `minAppVersion` is at or below 1.15.0, so none hits the loader's "requires API" warning. Plugins that branch on `requireApiVersion` take the newest path: Excalidraw (1.13.0: declarative settings; 1.12.2 and TaskNotes 1.12.2: `registerCliHandler`, feature-tested first), TaskNotes (1.10.1: Bases views, recorded but not rendered), Importer (1.14.0: Kanban base views), Iconize (1.7.2: `WorkspaceLeaf.loadIfDeferred()`), Editing Toolbar (0.15.0: `activeWindow`, `MenuItem.setSection`), Remotely Save (1.0.0: `requestUrl` instead of local CORS bypass). Lowering the reported version would push these plugins onto older paths that Jasper supports no better, so it stays.

### How to re-run the corpus

The harness, bundles and fixture vault live in the main checkout under `reference/plugin-corpus/` (gitignored): `plugins/<id>/` (HEAD-manifest bundles), `vault-fixture/` plus `vault-fixture-community-plugins.json`, and `harness/` (`probe-main.js`, `reseed.sh`, `pq.sh`, `top25.json`, earlier `run*-report.json`). The plugins are downloaded third-party code: run them only inside the test app.

1. Build a debug bundle with its own identifier, from `src-tauri/` (a separate identifier means a separate config folder, so the real `jasper.json` is never touched; use a unique suffix when several runs share the machine):
   `cargo tauri build --debug --bundles app --no-sign --config '{"identifier":"com.whit3rabbit.jasper.livecheck-<name>","bundle":{"fileAssociations":[]},"plugins":{"deep-link":{"desktop":{"schemes":[]}}}}'`
2. Copy `vault-fixture/` to a scratch folder, copy each `plugins/<id>/` into its `.jasper/plugins/<id>/`, and the fixture list into `.jasper/community-plugins.json`. Add the probe as `.jasper/plugins/aaa-jasper-probe/` (`probe-main.js` as `main.js`, plus a manifest); its id sorts first, so it loads first.
3. Open the scratch vault in the isolated test app. In **Settings > Community plugins**, turn off Restricted Mode for the scratch vault and review each test plugin. Older fixture scripts that seed `trusted_plugins` no longer grant approval. Review changed bundles again before rerunning.
4. `open -g target/debug/bundle/macos/jasper.app`. The probe sweeps settings tabs, views and notes, then writes `probe-report.json` at the vault root. `touch probe-skip-run` in the vault to skip the sweep.
5. `harness/pq.sh 'return app.plugins.enabledPlugins'` evaluates JS in the running app: it writes `probe-cmd.js` to the vault root and waits for `probe-out.json` (`{ok, value | error}`). Truncate `probe-out.json`, never delete it from the shell (the adapter answers from a cached file list, so a deleted file cannot be rewritten until restart).

The five bundles updated for the 2026-12-23 run are in `updates-2026-12-23/`, and the scripts that drive each plugin's main feature in `harness/features-2026-12-23/` (run `setup.js` through `pq.sh` first).

Caveats: a window in the background reports `document.hidden`, so CSS animations sit at frame 0 in captures (the settings modal looks invisible); that is not a bug. `requestAnimationFrame` pauses too, so Tasks blocks stay empty until the window shows (`setup.js` works around it), and a fully covered window can stop answering for minutes. Restore `jasper.json` from a backup after a run.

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
| Install / update | `plugin_catalog_install(id, repo)`: `repo` must be the one the registry lists for `id`. It reads `<repo>/HEAD/manifest.json` for the version, refuses a version on the **deprecation list**, then downloads `manifest.json`, `main.js` and optional `styles.css` from that release tag. The release manifest's id and version must match. The files are staged in the app cache dir, then installed through `install_plugin_from_dir` (atomic swap, `data.json` quarantine). Updating a trusted plugin keeps `data.json` and any other file the plugin made itself; the old `manifest.json`, `main.js` and `styles.css` are never carried over |
| Compat hint | The same call returns `compat: { desktop_only, unsupported_modules }`. It comes from a substring scan of `main.js` for literal `require("x")` calls that `plugin_loader.js` cannot satisfy (`fs`, `electron`, `@codemirror/search`, ...), plus `manifest.isDesktopOnly`. It is a heuristic: a guarded require may never run, and a computed one goes unseen |
| Consent | Install confirms first (name, author, repo). After the download, `trust_plugin` opens a native dialog (name, id, version, hash, what Jasper cannot provide) before anything executes. Declining a fresh install uninstalls it; declining an update leaves the new files untrusted, so the plugin stays off. Accepting pins the SHA-256 of the new `main.js`, then enables the plugin |
| Updates | `plugin_catalog_check_updates`: installed plugins the catalog lists whose repo manifest declares a newer, non-deprecated version |
| Kill-lists | `plugin_catalog_flagged` runs with Check for updates. It flags installed plugins whose **exact installed version** is in `community-plugin-deprecation.json` (`{ id: [versions] }`), or whose id is in `community-plugins-removed.json` (`[{ id, name, reason }]`), showing the registry's reason. Nothing is disabled automatically: most removals are archived repos, and the user decides. A removed plugin cannot be newly installed anyway, because install requires a catalog listing |

Live check of the real endpoints: `cargo test -p jasper --lib plugin_catalog -- --ignored`.

### Security Model vs Obsidian

| Control | Obsidian | Jasper |
|---|---|---|
| Code signing of plugins | None | None (neither app has an author key infrastructure; GitHub release assets are unsigned) |
| Review | Manual review once, when a plugin is first added to `obsidian-releases`; updates are not re-reviewed | Relies on the same registry; no review of its own |
| Integrity of downloads | HTTPS from GitHub; no hash check (inferred, not observed in `app.js`) | HTTPS with a host allowlist and size caps; id/version cross-checks against the registry and release manifest |
| Pinning after install | None: a changed `main.js` (update, sync, tampering) just runs | Per-device TOFU SHA-256 of `main.js` plus the permissions the manifest declares; a change to either stops it loading until the user re-trusts it |
| Execution gate | Vault-level Restricted Mode, stored in the vault (so it syncs) | Per-device trust store outside the vault, keyed by vault id; a synced `community-plugins.json` cannot enable code |
| Deprecated versions | `community-plugin-deprecation.json` consulted (`kc(id, version)` in `app.js`) | Refused on install/update; installed ones flagged |
| Removed plugins | `community-plugins-removed.json` is published; app use not confirmed | Not installable (not in catalog); installed ones flagged with the reason |
| Runtime privilege | Full Node.js + Electron (filesystem, processes, network) | Webview only, no Node.js; but full Tauri IPC and the app origin |
| Sandboxing | None | None. Plugins share the app origin and can call any IPC command the frontend can. Isolating them (iframe or worker plus a message bridge) would be a redesign, not a patch |

Takeaway: a malicious plugin is game over in both apps. Jasper narrows the window: no Node, no silent code swaps after trust, and no sync-delivered enablement. What remains is the trust decision itself. The next meaningful step would be plugin isolation from IPC.
