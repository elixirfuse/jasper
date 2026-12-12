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
| **Execution / trust gate** | Vault-level Restricted Mode (`plugins` toggle in `app.json`) | **Per-device** trust store (`trusted_plugins` + TOFU SHA-256 `trusted_plugin_hashes` of `main.js` in global `jasper.json`, keyed by vault id, revoked on uninstall) + `.jasper/community-plugins.json`; the loader reads `main.js` only through `read_trusted_plugin_main`, which verifies the pinned hash against the exact bytes it returns (no check-then-read race); a plugin folder must be named exactly its `manifest.id` or the scan skips it; a trusted plugin whose `main.js` changed (e.g. a sync update) is reported as "changed" and needs re-trust; `install_plugin` quarantines any pre-existing `data.json` → `data.json.bak` |
| **Code loader** | Electron `plugin-script-root` `<script>` tag or adapter read wrapped in CommonJS `Function`, with `module`/`exports`/`require` | Rust `read_trusted_plugin_main` (10 MB cap, hash-verified) evaluated via indirect `(0, eval)` IIFE with `module`/`exports`/`require`, `this === module.exports`, no forced strict mode, `//# sourceURL=jasper-plugin://<id>/main.js` |
| **CSS isolation** | Injects raw `styles.css` `<style>` before `customCss.styleEl` | Injects `styles.css` `<style id="plugin-css-<id>">` before `#app-theme-style`, scrubbed by `_sanitizePluginCss` (decodes escapes, strips `@import` and remote `url(...)`/`image-set(...)`) |
| **SVG sanitization** | Direct DOM / icon rendering | `setIcon()` sanitizes plugin SVG via `DOMPurify` (`USE_PROFILES: { svg: true, svgFilters: true }`) |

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

Obsidian's loader (`app.js` `zoe` + `_oe`) provides **13 active modules**, **12 deprecated CM6 aliases** (with console warnings), and a **Node.js/Electron fallback** (`ji(p)`) on desktop. Jasper (`src/js/plugins/plugin_loader.js`) provides `'obsidian'` and **7 stubbed CM6/Lezer modules** with no Node.js fallback.

| Module ID | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `'obsidian'` | Full `MV` export object (160 exports) | `window.__obsidianModule` shim |
| `@codemirror/view` | Live CodeMirror 6 `EditorView` / `ViewPlugin` / `Decoration` | Stub (`EditorView`, `keymap`, `placeholder`, `ViewPlugin`, `Decoration`, `WidgetType`, etc.) |
| `@codemirror/state` | Live CM6 state primitives | Stub (`EditorState`, `StateField`, `StateEffect`, `RangeSet`, `RangeSetBuilder`, `Text`, `EditorSelection`) |
| `@codemirror/language` | Live CM6 language primitives | Stub (`syntaxTree`, `syntaxHighlighting`, `foldGutter`, `LanguageSupport`, `StreamLanguage`, etc.) |
| `@codemirror/commands` | Live CM6 commands | Stub (`history`, `historyKeymap`, `indentMore`, `indentLess`) |
| `@lezer/common`, `@lezer/lr`, `@lezer/highlight` | Live Lezer parser/highlight packages | Stubs |
| `@codemirror/autocomplete`, `@codemirror/collab`, `@codemirror/lint`, `@codemirror/search`, `@codemirror/text` | Live CM6 modules (in `zoe`) | **Not provided** (throws `require(...) is not supported`) |
| Deprecated CM6 aliases (`@codemirror/fold`, `@codemirror/history`, etc., 12 total) | Mapped in `_oe` with deprecation warning | **Not provided** |
| Node.js / Electron (`fs`, `path`, `os`, `child_process`, `crypto`, `electron`, etc.) | Resolved via `ji(p)` on desktop | **Not provided** (no Node.js runtime in Tauri webview) |

**Loader lifecycle differences:**
- **CommonJS default unwrapping:** Both Obsidian and Jasper unwrap `exports.default` when present alongside `module.exports = PluginClass`.
- **Load vs CSS order:** Obsidian runs `await plugin.load()` then `await plugin.loadCSS()`; Jasper runs `await instance.loadCSS()` before `await instance.load()` so styles are present before `onload()` builds DOM.
- **Strict mode / `this`:** Jasper does not force `"use strict"` on plugin code (bundles carry their own directive) and binds top-level `this` to `module.exports`.
- **Hot-reload / settings watch:** Obsidian tracks `data.json` mtime and invokes `plugin.onExternalSettingsChange()` + `settingTab.update()`. Jasper sets `_lastDataModifiedTime = 0` but does not yet wire `onExternalSettingsChange()`.

---

## 4. API Surface Comparison

Obsidian 1.15.1 exports **160 symbols** from `'obsidian'`. Jasper currently implements the core lifecycle, vault I/O, settings builder, modal/menu, and frontmatter/fuzzy-search subsets.

### Lifecycle & `Plugin` Methods

| Symbol / Method | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `Component` (`load`, `unload`, `onload`, `onunload`, `addChild`, `removeChild`, `register`, `registerEvent`, `registerDomEvent`, `registerScopeEvent`, `registerInterval`) | Sync `load()`, `Promise.all` if async; LIFO unload | **1:1 match** (LIFO child & event teardown, `Events.offref` + `Scope.unregister` wired) |
| `Plugin.load()` | Awaits `onload()`, then loads `_children` | **1:1 match** |
| `Plugin.loadData()` / `saveData()` | Reads/writes `<manifest.dir>/data.json` via vault adapter | Invokes Rust `read_plugin_data` / `write_plugin_data` (atomic write, 2 MB read cap) |
| `Plugin.addCommand()` / `removeCommand()` | Prefixes `id` (`<plugin>:<id>`) and `name` (`<pluginName>: <name>`) | **Matches** (`id` and `name` prefixed); `removeCommand(id)` auto-prefixes; `callback` and `checkCallback` run (unavailable `checkCallback` commands are hidden from the palette); `editorCallback`/`editorCheckCallback` commands are hidden (no Editor shim) |
| `Plugin.addRibbonIcon()` / `addStatusBarItem()` / `addSettingTab()` | Registers UI items + auto-detaches on unload; tracks `this.settingTab` | Ribbon icon is a `button.ribbon-icon` in Jasper's single left rail (`#ribbon .ribbon-icons`); only `addIcon()`-registered ids render (Jasper does not bundle Lucide), otherwise the title's first letter is shown; no right ribbon. Status bar and setting tab auto-remove on unload |
| `Plugin.registerMarkdownPostProcessor()` | Registers on `MarkdownPreviewRenderer`, triggers `post-processor-change` | Runs in the reading view and page previews after Jasper's built-in post-processors, on the DOMPurify-sanitized DOM; `ctx` carries `sourcePath` only (`getSectionInfo()` returns `null`). Already-open views are not re-rendered when a plugin registers |
| `Plugin.registerMarkdownCodeBlockProcessor(lang, handler, sortOrder)` | Passes replacement container `div` and `ctx`; honors `sortOrder` | Replaces the `<pre>` with a `div.block-language-<lang>` container and passes it; language is `CSS.escape`d (`c++` works); ignores `sortOrder` |
| `Plugin.registerView()`, `registerExtensions()`, `registerEditorExtension()`, `registerEditorSuggest()`, `registerHoverLinkSource()`, `registerObsidianProtocolHandler()`, `registerCliHandler()` | Wired to live workspace, CM6 editor, protocol, and CLI | Stored in `App` registries with LIFO teardown; live workspace/CM6/CLI wiring is partial or stubbed |
| `Plugin.registerBasesView()` | `(id, registration)` via `internalPlugins.getEnabledPluginById("bases")` | `(ctor)` via `app.viewRegistry` |
| `Plugin.registerPropertyType()` | In-memory property type registration without mutating `types.json` (1.16+) | **Matches** (null-prototype `app.metadataTypeManager` + LIFO unload cleanup) |
| `Plugin.registerGlobalFunc()` / `registerInstanceFunc()` | `(fn)` / `(type, fn)` | `(name, fn)` on `window` / `this`; unload restores any prior `window[name]` |
| `Plugin.onUserEnable()` / `onUserDisable()` | Has `onUserEnable()`; no `onUserDisable()` | Has both `onUserEnable()` and `onUserDisable()` (Jasper extension) |

### `App` Subsystems & Utilities

| Area | Obsidian 1.15.1 (confirmed) | Jasper |
|---|---|---|
| `app.vault` | `Events` subclass; `TFile`/`TFolder`/`Vault` CRUD, `getResourcePath`, `configDir` (`.obsidian`) | `Events` subclass; routes CRUD to Rust `api.*` commands, `trash(file, true)` surfaces OS trash errors instead of falling back silently to `.trash/`, emits `create`/`modify`/`delete`/`rename` per file from each `vault://changed-batch` watcher event and `plugin-load` after boot, `getResourcePath` uses `jasper-vault://`, `configDir` is `'.jasper'` |
| `app.workspace` | Full split/tabs/leaf/floating tree, `activeLeaf`, `getActiveViewOfType(MarkdownView)`, layout persistence & events | `Events` subclass (`'property-menu'` etc. supported), `leftRibbon`/`rightRibbon`, `onLayoutReady()` (flushed after plugin boot), `containerEl`; leaf/active-file hooks (`_getLeavesOfType`, `_getActiveFile`, `_getActiveViewOfType`, etc.) currently default to stubs |
| `app.metadataCache` | Live frontmatter, headings, links, embeds, tags, backlinks, `resolvedLinks` | `Events` subclass; hooks (`_metadataGetCache`, `_metadataResolveLink`, `_metadataGetBacklinks`) currently default to stubs (`null` / `{ data: {} }`) |
| `app.fileManager` | `generateMarkdownLink`, `processFrontMatter` (atomic YAML read-modify-write), `createNewNote`, `renameFile`, `trashFile` | `generateMarkdownLink`, `createNewNote`, `trashFile` (resolves `boolean`); `processFrontMatter` is a no-op stub |
| `app.commands` | Command palette & hotkey execution | Wired (`addCommand`, `removeCommand`, `executeCommandById`, `isCommandAvailable`, `registerPluginCommand` → Command Palette & `handleAction`); command `hotkeys` are not bound |
| `app.plugins` | Full `PluginManager` (`plugins`, `enabledPlugins`, `manifests`, `getPlugin`, `enablePlugin`, etc.) | Read facade (`plugins`, `enabledPlugins`, `getPlugin`); Settings toggles live-reconcile and invoke `onUserEnable()` / `onUserDisable()` |
| `app.setting` | Full settings modal & `SettingTab` / `PluginSettingTab` / `Setting` / `SettingGroup` | `addSettingTab`, `removeSettingTab`, `open`, `openTabById` (renders registered `SettingTab`s in Settings + `⚙` button); `SettingGroup`, `Setting` (`.addSearch()`, `.setDisabled()`, `.setHeading()`, `.setClass()`, `.setId()`) + 8 control components (`Text`, `Search`, `TextArea`, `Toggle`, `Dropdown`, `Button`, `Slider`, `Color`) |
| `Modal` / `Notice` / `Menu` | Full modal stack (`modalEl`, `titleEl`, `contentEl`, `scope`, close button), `ConfirmationModal`, toast stack, native/DOM context menu | `Modal` (`modalEl`, `titleEl`, `contentEl`, `scope`, `setTitle()`, `setContent()`), `ConfirmationModal` & `ConfirmationButton`, `Notice` (`noticeEl`, `setMessage`, `hide`); `FuzzySuggestModal`/`SuggestModal` expose `inputEl` (`autocorrect="off"`) without a built-in list renderer; `Menu.showAtPosition()` logs to console |
| DOM prototype extensions | `HTMLElement.prototype.empty()`, `createEl()`, `createDiv()`, `createSpan()`, `addClass()`, `removeClass()`, `setText()`, `detach()`, etc. | **Polyfilled** (`src/js/obsidian/dom.js`): `empty`, `detach`, `insertAfter`, `indexOf`, `setChildrenInPlace`, `appendText`, `createEl`/`createDiv`/`createSpan`/`createSvg`, `doc`/`win`, `getText`/`setText`, `addClass(es)`/`removeClass(es)`/`toggleClass`/`hasClass`, `setAttr(s)`/`getAttr`, `matchParent`, `find`/`findAll`/`findAllSelf`, `getCssPropertyValue`, `isActiveElement`, `show`/`hide`/`toggle`/`toggleVisibility`/`isShown`, `setCssStyles`/`setCssProps`, `innerWidth`/`innerHeight`, `onClickEvent`, delegated `on`/`off`; globals `createEl`, `createDiv`, `createSpan`, `createSvg`, `createFragment`, `fish`, `fishAll`, `activeDocument`, `activeWindow`, `sleep`. Installed lazily right before the first community plugin is evaluated, non-enumerable, never overriding an existing name; no helper parses HTML |
| `requestUrl()` / `request()` | Main-process Electron HTTP (`net.request`), bypasses CORS, returns `{ status, headers, arrayBuffer, json, text }` | Rust-proxied via `plugin_request_url` (`ureq`, HTTP/HTTPS only, 5 MB cap, 30 s timeout), bypasses CORS with CSP `connect-src` locked down; string or `ArrayBuffer`/typed-array bodies, honors `contentType`; returns `{ status, headers, text, json, arrayBuffer }` (body transported as base64), throws on `>= 400` unless `throw: false` |
| `apiVersion` / `requireApiVersion()` | `'1.15.1'` / `'1.16.0'` EA / semver `>=` check | `'1.16.0'` / semver `>=` check |
| Search & Diagram Loaders | `prepareFuzzySearch`, `prepareSimpleSearch` (diacritic + Latin transliteration), `loadMermaid` (Pele-backed), `loadPixi` | `prepareFuzzySearch` & `prepareSimpleSearch` (diacritic + Latin transliteration folding), `loadMermaid()` (lazy-loads `vendor/pele.min.js` + `DOMPurify` SVG sanitization), `loadPixi()` (resolves `window.PIXI || null`; Graph View uses Canvas 2D) |
| `Platform` | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isIosApp`, `isAndroidApp`, `isPhone`, `isTablet`, `isMacOS`, `isWin`, `isLinux`, `isSafari`, capability getters | `isDesktop`, `isDesktopApp`, `isMobile`, `isMobileApp`, `isMacOS`, `isWin`, `isLinux` |
| Missing popular exports | `moment`, `parseYaml`, `stringifyYaml`, `getAllTags`, `parseFrontMatterTags`, `ExtraButtonComponent`, `TextFileView`, `MarkdownView.editor`, `Editor`, `SecretStorage` | Not yet implemented (`htmlToMarkdown` delegates to `JasperTurndown` when loaded, otherwise returns raw string) |

---

## 5. Default & Compatible Plugins

### Core Plugins (Default Built-ins)

Jasper tracks **30 core plugin IDs** in `CORE_PLUGIN_DEFAULTS` (`src-tauri/src/plugins/state.rs`, persisted in `.jasper/core-plugins.json`):

- **Enabled by default (19):** `backlinks`, `bases`, `bookmarks`, `canvas`, `command-palette`, `daily-notes`, `file-recovery`, `files`, `graph`, `note-composer`, `outgoing-links`, `outline`, `page-preview`, `quick-switcher`, `search`, `sync`, `tags-view`, `templates`, `word-count`.
- **Disabled by default (11):** `audio-recorder`, `footnotes-view`, `format-converter`, `properties-view`, `publish`, `random-note`, `slash-commands`, `slides`, `unique-note-creator`, `web-viewer`, `workspaces`.
- **Implementation model:** Unlike community plugins, Jasper's core plugins are **native built-in app features** — they are **not** JS bundles loaded from `.jasper/plugins/` (which ensures an attacker-writable vault cannot shadow a core ID to bypass the per-device consent gate).
- **Pre-bundled community plugins:** **None.** A new Jasper vault has no `.jasper/plugins/` packages until the user installs them.
- **Core ID mapping:** Several core IDs differ from Obsidian's (e.g. `files` vs `file-explorer`, `search` vs `global-search`, `quick-switcher` vs `switcher`). See [VAULT.md](./VAULT.md#core-pluginsjson--different-ids) for the full mapping table.

### Community Plugin Compatibility Matrix

| Plugin Category | Compatibility Today | Why / Limiting Factors |
|---|---|---|
| **Simple command, ribbon, status-bar, and vault-CRUD plugins** (using standard DOM, `addCommand`, `addRibbonIcon`, `addStatusBarItem`, `loadData`/`saveData`, `app.vault`, `Notice`) | **High** | Lifecycle, `Events.offref`, `Scope.unregister`, `loadData`/`saveData`, `exports.default` unwrapping, `Notice`, and Obsidian's DOM helpers (`createEl`, `empty`, `addClass`, ...) are wired. |
| **Settings-heavy pure-JS plugins** (using `PluginSettingTab` + `Setting`) | **High** | `Setting` and its 8 control components work, and the `containerEl.empty()` / `createEl()` calls nearly every `display()` makes are polyfilled. |
| **Modal / Suggest UI plugins** (`FuzzySuggestModal`, `SuggestModal`, `Menu`) | **Low–Medium** | `Modal` (`modalEl`, `titleEl`, `contentEl`, `scope`) works for custom DOM modals; `FuzzySuggestModal` / `SuggestModal` lack built-in search input/list rendering, and `Menu.showAtPosition` only logs. |
| **Markdown / Metadata / Frontmatter plugins** (Dataview, Templater, Tag Wrangler, etc.) | **Blocked** | `app.metadataCache` and `app.workspace` leaf/active-file hooks are stubs; `fileManager.processFrontMatter` is a no-op; `moment` and `parseYaml`/`stringifyYaml` are absent. Simple code-block renderers (no metadata access) now work in the reading view. |
| **Editor / CodeMirror 6 plugins** (vim enhancements, linter, syntax/folding extensions) | **Blocked** | `@codemirror/*` and `@lezer/*` are no-op stubs; `registerEditorExtension` does not attach to Jasper's CM6 instance; `MarkdownView.editor` is not implemented. |
| **Network / Sync / AI / Web-clipper plugins** | **Medium** (HTTP via `requestUrl`) | `requestUrl()` now proxies HTTP/HTTPS through Rust (`ureq`), bypassing webview CORS; plugins using `window.fetch()` directly or DOM helpers are still blocked. |
| **Desktop-only Node/Electron plugins** (git wrappers, terminal plugins, `fs`/`child_process` tools) | **Incompatible** | Jasper runs in a Tauri webview with no Node.js or Electron `require()` runtime. |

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

### Can Jasper Pull From It?

**Yes.** The catalog and release assets are public static files on GitHub. Jasper already has the local install shell (`install_plugin` atomic swap into `.jasper/plugins/<id>/`, `uninstall_plugin`, `trust_plugin` per-device consent gate, and the "Browse" / "Check for updates" UI buttons in `src/js/settings_panels/community_plugins.js`).

To pull directly from Obsidian's marketplace without weakening Jasper's webview CSP:

1. **Fetch in Rust, not in the webview:** Keep `tauri.conf.json` `connect-src` restricted to `'self' ipc: http://ipc.localhost`. Expose Tauri commands (e.g. `fetch_plugin_catalog`, `install_marketplace_plugin`, `check_plugin_updates`) using Rust HTTP (`ureq` with TLS, now a regular dependency in `Cargo.toml` powering `plugin_request_url`).
2. **Enforce strict host + path allowlists and size caps in Rust:**
   - Only allow HTTPS requests to `raw.githubusercontent.com` (catalog + `versions.json`) and `github.com` / GitHub release CDN redirects (`objects.githubusercontent.com`) when downloading a specific `<repo>`'s release assets.
   - Cap downloaded `manifest.json` (`256 KB`), `main.js` / `styles.css` (e.g. `1–5 MB`), and catalog JSON, and validate `manifest.id === catalogEntry.id` (matching Obsidian's `"Plugin ID mismatch"` check).
   - Consult `community-plugin-deprecation.json` and `versions.json` against Jasper's `apiVersion` (`1.16.0`).
3. **Install through the existing security boundary:**
   - Stage into `.tmp-*` and atomically rename into `<vault>/.jasper/plugins/<id>/` (reusing `resolve_plugin_dir` + `load_manifest` validation).
   - Require explicit user action in the Browse modal to call `trust_plugin(vaultId, id)` + `setCommunityPlugins(...)` before `_bootPlugins` evaluates `main.js`.
4. **Surface compatibility warnings before install:** Because Jasper lacks Node.js and real CM6 module bindings, the Browse UI should warn when a plugin has `isDesktopOnly: true` or statically references `require('electron')` / `require('fs')` / `@codemirror/*`, until Jasper ships fuller `app.workspace` / `app.metadataCache` bindings.
