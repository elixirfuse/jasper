# Jasper Plugin API

Jasper's plugin API is **Obsidian-compatible** — community plugins written for Obsidian's `Plugin` and `Component` classes should load and run with minimal or no modification.

## Table of Contents

- [Quick Start](#quick-start)
- [Manifest Format](#manifest-format)
- [Plugin Lifecycle](#plugin-lifecycle)
- [Component API](#component-api)
- [Plugin API](#plugin-api)
- [App API](#app-api)
- [Obsidian Module Exports](#obsidian-module-exports)
- [Require Module Map](#require-module-map)
- [Enable-State Persistence](#enable-state-persistence)
- [Forward & Backward Compatibility](#forward--backward-compatibility)
- [Known Inconsistencies with Obsidian](#known-inconsistencies-with-obsidian)

---

## Quick Start

A minimal Jasper plugin:

```js
// main.js — loaded from <vault>/.jasper/plugins/my-plugin/main.js
const { Plugin, Notice } = require('obsidian');

module.exports = class MyPlugin extends Plugin {
  async onload() {
    console.log('MyPlugin loaded');

    // Register a command
    this.addCommand({
      id: 'hello-world',
      name: 'Say hello',
      callback: () => new Notice('Hello from MyPlugin!'),
    });

    // Register a ribbon icon
    this.addRibbonIcon('star', 'My Plugin', () => {
      new Notice('Ribbon clicked!');
    });

    // Load persisted data
    const data = await this.loadData();
    console.log('Stored data:', data);
  }

  onunload() {
    console.log('MyPlugin unloaded');
  }
};
```

### Required Files

```
.vault/.jasper/plugins/my-plugin/
├── manifest.json   # Required — plugin metadata
├── main.js         # Required — plugin entry point
├── styles.css      # Optional — auto-loaded on init
└── data.json       # Optional — read/written via loadData()/saveData()
```

---

## Manifest Format

`manifest.json` — the plugin descriptor loaded from `<pluginDir>/manifest.json`.

| Field | Type | Required | Description |
|---|---|---|---|
| `id` | string | **Yes** | Unique plugin identifier (e.g. `my-plugin`) |
| `name` | string | **Yes** | Human-readable plugin name |
| `version` | string | No | Semantic version (e.g. `1.0.0`) |
| `author` | string | No | Plugin author name |
| `description` | string | No | Short description of the plugin |
| `minAppVersion` | string | No | Minimum Obsidian API version; a warning is logged when newer than Jasper's `apiVersion` (`1.16.0`) |
| `isDesktopOnly` | boolean | No | If `true`, plugin only loads on desktop (default: `false`) |

**Unknown fields are preserved** through serde's `#[serde(flatten)]` catch-all — newer manifest keys added by future Jasper/Obsidian versions won't be silently dropped when the manifest is read and re-serialized.

Example:

```json
{
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "author": "Jane Dev",
  "description": "Does something useful.",
  "minAppVersion": "0.1.0",
  "isDesktopOnly": false
}
```

If `id` or `name` is missing or empty, or the plugin folder name differs from `id`, the plugin is skipped with a warning — it never bricks the vault open or blocks other plugins from loading. The folder rule is a security check: per-device trust is pinned per id against `.jasper/plugins/<id>/main.js`.

---

## Plugin Lifecycle

```
enablePlugin(id)
  → loadManifest()                    # parse manifest.json
  → read_trusted_plugin_main(id)      # read main.js + verify pinned SHA-256 in one read
  → eval main.js                      # indirect eval with require('obsidian')
  → new PluginClass(app, manifest)    # instantiate Plugin subclass
  → plugin.loadCSS()                  # inject styles.css (if present)
  → plugin.load()                     # → await onload()
                                         → load child components
```

### Load Order

1. Plugins are loaded **alphabetically by id** (deterministic order).
2. Each plugin's `onload()` is **awaited** before the next plugin starts.
3. After all plugins load, `app.vault` emits `'plugin-load'` and any queued `onLayoutReady()` callbacks fire.

### Unload Order

```
disablePlugin(id)
  → plugin.unload()
    → children.unload()          # LIFO — last child added unloads first
    → teardown callbacks()       # LIFO — register() closures run in reverse
    → onunload()                 # plugin's own cleanup hook
  → CSS <style> removed
```

Teardown is **LIFO** (last-in-first-out) — a registration that depends on an earlier one tears down first, so its dependent still exists when it runs.

---

## Component API

`Component` is the base lifecycle/teardown primitive. Every `Plugin` extends it. Mirrors Obsidian's `Component` 1:1.

### Constructor

```js
new Component()
```

### Properties

| Property | Type | Description |
|---|---|---|
| `_loaded` | boolean | `true` after `load()`, `false` after `unload()` |

### Lifecycle Methods

#### `load()`
Marks the component as loaded and runs `onload()`. Loads any children added before this point. **Idempotent** — calling twice without an intervening `unload()` is a no-op.

```js
component.load();  // fires onload(), loads children
```

#### `unload()`
Recurses into children (LIFO), drains queued teardown closures (LIFO), then calls `onunload()`. **Idempotent** — calling twice does not re-run teardown.

```js
component.unload();
```

#### `onload()`
Override in your subclass to set up the component. May be `async` — Plugin's `load()` awaits it.

```js
async onload() {
  // Set up your component
}
```

#### `onunload()`
Override in your subclass to clean up. Fires **after** all registered teardowns and child unloads have completed.

```js
onunload() {
  // Tear down your component
}
```

### Registration Methods

Every `register*()` method queues a teardown closure that runs on `unload()` — **no manual cleanup needed**. The closure runs in LIFO order relative to other registrations.

#### `register(callback)`
Queue an arbitrary teardown callback.

```js
this.register(() => {
  // cleanup
});
```

#### `registerEvent(eventRef)`
Track an event subscription so it auto-unsubscribes on unload. The eventRef must have shape `{ e: emitter, offref(eventRef) }` (Obsidian's standard shape).

```js
this.registerEvent(this.app.vault.on('rename', (file, oldPath) => {
  // handle rename
}));
```

#### `registerScopeEvent(eventRef)`
Track a scope-registered callback so it auto-unregisters on unload. EventRef shape: `{ scope, unregister(eventRef) }`.

```js
this.registerScopeEvent({ scope: keyScope });
```

#### `registerDomEvent(el, event, callback, options)`
`addEventListener` with automatic `removeEventListener` on unload.

```js
this.registerDomEvent(document, 'click', (evt) => {
  // handle click
});
```

#### `registerInterval(id)`
Track a `setInterval` so it auto-`clearInterval`s on unload. Returns the id for chaining.

```js
this.registerInterval(setInterval(() => {
  // periodic work
}, 1000));
```

#### `addChild(component)`
Add and auto-load a child component. `unload()` recurses into children (LIFO) before draining this component's own registrations.

```js
const child = this.addChild(new SomeComponent());
// child.load() already called
```

#### `removeChild(component)`
Remove and unload a child component ahead of the parent's own `unload()`. No-op if the component isn't a tracked child.

---

## Plugin API

`Plugin extends Component`. Every plugin's `main.js` must export a `Plugin` subclass (as `module.exports` or `module.exports.default`).

### Constructor

```js
class MyPlugin extends Plugin {
  constructor(app, manifest) {
    super(app, manifest);
  }
}
```

| Parameter | Type | Description |
|---|---|---|
| `app` | `App` | The Jasper App singleton |
| `manifest` | `object` | The parsed `manifest.json` + runtime `dir` field |

### Properties

| Property | Type | Description |
|---|---|---|
| `app` | `App` | The Jasper App singleton |
| `manifest` | `object` | Plugin manifest including `id`, `name`, `version`, `dir`, etc. |
| `_userDisabled` | boolean | `true` when the user explicitly toggled the plugin off |

### Lifecycle Hooks

#### `async load()`
Plugin override of `Component.load()`. **Awaits `onload()`** before loading children. Called by the loader after instantiation and `loadCSS()`.

#### `async loadCSS()`
Reads `<pluginDir>/styles.css` and injects it as a `<style id="plugin-css-<id>">`. The `<style>` tag is auto-removed on unload. Called by the loader before `load()`. If no `styles.css` exists, this is a silent no-op.

#### `onUserEnable()`
Called when the user toggles the plugin **ON** in Settings. Override to re-run setup that was torn down by `onUserDisable()`. Default no-op.

#### `onUserDisable()`
Called when the user toggles the plugin **OFF** in Settings. Override to persist state or show a confirm dialog. Default no-op.

### UI Registration

#### `addRibbonIcon(icon, title, callback) → HTMLElement`

Add an icon to the left ribbon bar.

```js
const el = this.addRibbonIcon('star', 'My Plugin', (evt) => {
  new Notice('Clicked!');
});
```

Returns the ribbon `<button>`, mounted in Jasper's left rail. Only icon ids registered with `addIcon()` render; Obsidian's bundled Lucide ids fall back to the title's first letter. Auto-removed on unload.

#### `addStatusBarItem() → HTMLElement`

Add a div to the status bar.

```js
const el = this.addStatusBarItem();
el.textContent = 'My Plugin loaded';
```

Returns the status bar element. Auto-removed on unload.

#### `addCommand(command) → object`

Register a command (appears in the command palette). The id is namespaced `<pluginId>:<id>` and the display name `<Plugin name>: <name>`, as in Obsidian. `callback` and `checkCallback` are supported; commands whose `checkCallback(true)` returns false are hidden. `editorCallback` / `editorCheckCallback` commands are hidden (no Editor shim yet). The `hotkeys` field is not bound.

```js
this.addCommand({
  id: 'do-thing',
  name: 'Do a thing',
  callback: () => { /* ... */ },
  // Optional: hotkeys: [{ modifiers: ['Mod', 'Shift'], key: 'T' }]
});
```

Returns the namespaced command object. Auto-removed on unload.

#### `removeCommand(id)`

Remove a previously registered command by its id.

#### `addSettingTab(tab) → SettingTab`

Register a settings tab.

```js
class MySettingTab extends PluginSettingTab {
  display() {
    const { containerEl } = this;
    containerEl.innerHTML = '';
    new Setting(containerEl)
      .setName('My setting')
      .setDesc('Description')
      .addToggle(toggle => {
        toggle.setValue(true);
        toggle.onChange(async (value) => {
          await this.plugin.saveData({ enabled: value });
        });
      });
  }
}
this.addSettingTab(new MySettingTab(this.app, this));
```

Auto-removed on unload.

#### `registerView(type, viewCreator)`

Register a custom view type.

```js
this.registerView('my-view', (leaf) => new MyItemView(leaf));
```

Auto-unregistered on unload.

#### `registerExtensions(extensions, type)`

Register CodeMirror extensions for a specific view type.

#### `registerMarkdownPostProcessor(postProcessor) → function`

Register a post-processor that transforms the reading view (and page previews) after Jasper's built-in post-processors run on the sanitized DOM. `ctx.sourcePath` is set; `ctx.getSectionInfo()` returns `null`. Views already open are not re-rendered when a plugin registers.

```js
this.registerMarkdownPostProcessor((el, ctx) => {
  // Modify el (the rendered HTML container)
  el.querySelectorAll('.my-custom-class').forEach(span => {
    // transform
  });
});
```

Returns the post-processor function. Auto-unregistered on unload.

#### `registerMarkdownCodeBlockProcessor(language, handler)`

Shorthand to register a post-processor scoped to a specific code block language. As in Obsidian, the fenced `<pre>` is replaced by a `div.block-language-<lang>` container, which is passed as `el`. `sortOrder` is ignored.

```js
this.registerMarkdownCodeBlockProcessor('my-lang', (source, el, ctx) => {
  // Process code block content
});
```

### Editor Registration

#### `registerEditorExtension(ext)`

Register a CodeMirror 6 extension on all editor views.

```js
this.registerEditorExtension(myExtension);
```

Auto-unregistered on unload.

#### `registerEditorSuggest(suggest)`

Register an editor suggest provider for autocomplete.

```js
this.registerEditorSuggest({
  // Obsidian-compatible suggest shape
});
```

Auto-removed on unload.

#### `registerHoverLinkSource(source, displayText)`

Register a hover link source for page-preview popups.

#### `registerObsidianProtocolHandler(action, handler)`

Register a handler for `obsidian://` protocol links.

#### `registerCliHandler(command, handler, completion, condition)`

Register a CLI command handler for the CLI/TUI daemon.

#### `registerBasesView(ctor)`

Register a view constructor for `.base` database views.

#### `registerPropertyType(name, type)`

Register an in-memory property type on `app.metadataTypeManager` without modifying `.jasper/types.json`. Auto-unregisters on plugin unload (Obsidian 1.16+ parity).

```js
this.registerPropertyType('priority', 'number');
```

#### `registerCodeMirror(callback)`

**No-op shim.** Real CM6 integration is managed through `registerEditorExtension()`. Matches Obsidian's deprecated `registerCodeMirror` signature so plugins that call it don't crash.

### Global/Instance Functions

#### `registerGlobalFunc(name, fn)`

Register a function on the global `window` scope. On unload the previous `window[name]` (if any) is restored.

#### `registerInstanceFunc(name, fn)`

Register a function on the plugin instance. Auto-removed on unload.

### Data Persistence

#### `async loadData() → any`

Read and parse `<pluginDir>/data.json`. Returns `null` if the file doesn't exist or can't be read.

```js
const data = await this.loadData();
```

#### `async saveData(data)`

Atomically write `data` to `<pluginDir>/data.json`. Rejects on failure (as in Obsidian), so `await` it.

```js
await this.saveData({ myKey: 'myValue' });
```

---

## App API

The `App` singleton is passed to every plugin's constructor as `this.app`. It provides access to the vault, workspace, metadata cache, commands, and settings.

### `app.vault` — File Operations

The `Vault` class extends `Events` and provides CRUD operations on vault files.

```js
// Read a file
const content = await this.app.vault.read(file);

// Modify a file
await this.app.vault.modify(file, newContent);

// Create a new file
await this.app.vault.create('path/to/note.md', '# Hello');

// Delete a file (trash by default, pass true for permanent)
await this.app.vault.delete(file);

// Move to OS trash (system=true) or vault trash (explicit error on failure)
await this.app.vault.trash(file, true);

// Rename a file
await this.app.vault.rename(file, 'path/to/new-name.md');

// List all markdown files
const files = this.app.vault.getMarkdownFiles();

// Get a file or folder by path
const file = this.app.vault.getAbstractFileByPath('Notes/Hello.md');

// Get resource URL for embedding
const url = this.app.vault.getResourcePath(file);
```

### `app.metadataCache` — Metadata

Provides access to cached frontmatter, links, tags, and backlinks.

```js
// NOTE: metadataCache hooks are stubs today: getCache() returns null,
// getFirstLinkpathDest() returns null, getBacklinksForFile() returns { data: {} }.
const cache = this.app.metadataCache.getCache('path/to/note.md');

// Resolve a wikilink to a file
const file = this.app.metadataCache.getFirstLinkpathDest(
  'Target Note',
  'path/to/source.md'
);

// Get backlinks for a file
const backlinks = this.app.metadataCache.getBacklinksForFile(file);
```

### `app.workspace` — Window Management

`Workspace` extends `Events` (`on`, `off`, `offref`, `trigger`, `tryTrigger`), so workspace events such as `'property-menu'`, `'file-menu'`, and `'layout-change'` work directly with `this.registerEvent(...)`.

```js
// Subscribe to workspace events (auto-cleaned via registerEvent)
this.registerEvent(this.app.workspace.on('property-menu', (menu, key) => {
  // add custom property actions
}));

// Get the active file
const file = this.app.workspace.getActiveFile();

// Get leaves of a specific view type
const leaves = this.app.workspace.getLeavesOfType('markdown');

// Get a new leaf (split pane)
const leaf = this.app.workspace.getRightLeaf(false);

// Iterate all root leaves
this.app.workspace.iterateRootLeaves(leaf => {
  // ...
});

// Register an on-layout-ready callback
this.app.workspace.onLayoutReady(() => {
  // Workspace layout is rendered
});

// Workspace container element
const workspaceEl = this.app.workspace.containerEl;
```

### `app.commands` — Command Registry

```js
// Add a command (prefer this.addCommand() in plugins)
this.app.commands.addCommand({ id: 'my-command', name: 'My Command', callback });

// Execute a command by id
this.app.commands.executeCommandById('my-command');
```

### `app.metadataTypeManager` — In-Memory Property Types

```js
// Inspect expected property type registered via Plugin.registerPropertyType()
const info = this.app.metadataTypeManager.getTypeInfo('priority');
// → { name: 'priority', expected: { type: 'number' } } or { name, expected: null }
```

### `app.fileManager` — File Utilities

```js
// Create a new note in a folder (defaults filename to 'Untitled.md')
const note = await this.app.fileManager.createNewNote(folder, 'Daily Note', '# Hello');

// Trash a file (resolves boolean: true on success, false on failure)
const ok = await this.app.fileManager.trashFile(note);

// Generate a wikilink to a file
const link = this.app.fileManager.generateMarkdownLink(file, sourcePath);

// processFrontMatter is a no-op stub today (the callback is not invoked).
this.app.fileManager.processFrontMatter(file, (frontmatter) => {});
```

### `app.setting` — Settings

```js
// Open settings to a specific tab
this.app.setting.openTabById('my-plugin');
```

### `app.plugins` — Community Plugin Registry

```js
// Inspect loaded community plugins
const loaded = this.app.plugins.plugins;       // { [id]: Plugin }
const enabled = this.app.plugins.enabledPlugins; // Set<string>
const other = this.app.plugins.getPlugin('other-plugin');
```

---

## Obsidian Module Exports

`require('obsidian')` returns the following object:

### Base Classes
- `Component` — Lifecycle base class
- `Plugin` — Plugin base class (extends `Component`, includes `registerPropertyType`)
- `App` — Application singleton
- `Workspace` — Workspace manager (extends `Events`)
- `Vault` — Vault file operations (extends `Events`)
- `Events` — Event emitter base class (`on`, `off`, `offref`, `trigger`, `tryTrigger`)

### File Types
- `TAbstractFile` — Abstract file base
- `TFile` — Concrete file (has `basename`, `extension`)
- `TFolder` — Folder (has `children`, `isRoot()`)
- `FileSystemAdapter` — Low-level filesystem adapter

### Settings UI
- `SettingGroup` — Standalone setting section builder (`.setHeading()`, `.addClass()`, `.addSetting()`, `.addSearch()`, `.addSearchControl()`, works outside `SettingTab`)
- `Setting` — Settings item builder (`.setName()`, `.setId()`, `.setClass()`, `.setHeading()`, `.setDisabled()`, `.addSearch()`, `.addToggle()`, `.addText()`, etc.)
- `SettingTab` / `PluginSettingTab` — Settings tab base class
- `TextComponent`, `SearchComponent` (`autocapitalize`/`autocorrect`/`spellcheck` off), `TextAreaComponent`, `ToggleComponent`, `DropdownComponent`, `ButtonComponent`, `SliderComponent`, `ColorComponent` (each supports `.setDisabled()`)

### Views
- `MarkdownView` — Markdown editor view (stub)
- `ItemView` — Custom item view base (stub)
- `WorkspaceLeaf` — Workspace leaf class (stub)

### Modals
- `Modal` — Base modal with `modalEl`, `titleEl`, `contentEl`, `scope`, `setTitle()`, `setContent()`, `open()`, `close()`, `onOpen()`, `onClose()`
- `ConfirmationModal` & `ConfirmationButton` — Confirmation prompt with `.addClass()`, `.addCheckbox()`, `.addButton()`, `.addCancelButton()`
- `FuzzySuggestModal` — Fuzzy-search selection modal (`inputEl` with `autocorrect="off"`)
- `SuggestModal` — Suggestion selection modal (`inputEl` with `autocorrect="off"`)
- `Menu` — Context menu builder

### Markdown
- `MarkdownRenderer` — Static `renderMarkdown()` for reading view rendering
- `MarkdownPreviewRenderer` — `createCodeBlockPostProcessor()` helper
- `MarkdownRenderChild` — Lifecycle child component bound to a `containerEl` (`extends Component`)
- `getFrontMatterInfo(contents)` — Detect frontmatter boundaries in raw markdown
- `parseFrontMatterEntries(contents)` — Parse YAML frontmatter key-value pairs
- `parseFrontMatterAliases(frontmatter)` — Extract aliases from frontmatter object
- `htmlToMarkdown(html)` — HTML→Markdown conversion via `window.JasperTurndown` when loaded (falls back to raw string)

### Search
- `prepareFuzzySearch(query)` → diacritic & Latin-transliteration-folded fuzzy scorer `(text) => { score, matched, matches } | null`
- `prepareSimpleSearch(query)` → whitespace-tokenized, diacritic/transliteration-folded scorer `(text) => { score, matched, matches } | null`
- `sortSearchResults(results)` → sorted array by score descending

### Keyboard
- `Keymap` — Utilities: `isModEvent()`, `isModifier()`, `interpret()`, `getModifiers()`
- `Scope` — Keyboard scope with `register()` (returns eventRef) / `unregister()`

### Types
- `Pos` — Cursor position `{ line, ch }`
- `Loc` — Location `{ line, col, offset }`

### DOM helpers
Obsidian's DOM prototype helpers and globals are available once a plugin loads: `empty`, `detach`, `insertAfter`, `indexOf`, `setChildrenInPlace`, `appendText`, `createEl`/`createDiv`/`createSpan`/`createSvg`, `doc`/`win`, `getText`/`setText`, `addClass(es)`/`removeClass(es)`/`toggleClass`/`hasClass`, `setAttr(s)`/`getAttr`, `matchParent`, `find`/`findAll`/`findAllSelf`, `getCssPropertyValue`, `isActiveElement`, `show`/`hide`/`toggle`/`toggleVisibility`/`isShown`, `setCssStyles`/`setCssProps`, `innerWidth`/`innerHeight`, `onClickEvent`, delegated `on`/`off`; globals `createEl`, `createDiv`, `createSpan`, `createSvg`, `createFragment`, `fish`, `fishAll`, `activeDocument`, `activeWindow`, `sleep`. `createEl(tag, info, callback)` accepts Obsidian's `DomElementInfo` (`cls`, `text`, `attr`, `title`, `href`, `type`, `placeholder`, `value`, `parent`, `prepend`) or a bare class string.

### Utilities
- `apiVersion` — Emulated Obsidian API version string (`'1.16.0'`)
- `requireApiVersion(version)` — Semver `>=` check against `apiVersion`
- `Notice` — Toast notification (`noticeEl`, `messageEl`, `setMessage()`, `hide()`)
- `debounce(fn, timeout, immediate)` — Debounce function
- `normalizePath(path)` — Normalize file paths
- `requestUrl(opts)` / `request(opts)` — Rust-proxied HTTP (string or `ArrayBuffer` body, `contentType`, `throw`)
- `loadMermaid()` — Lazy-loads Pele (`vendor/pele.min.js`) and resolves a Pele-backed `window.mermaid` compatibility API (`initialize`, `render`, `parse`, `mermaidAPI`) with DOMPurify SVG sanitization
- `loadPixi()` — Resolves `window.PIXI || null` (Jasper's Graph View uses Canvas 2D rather than PixiJS)
- `addIcon(id, svg)`, `getIcon(id)`, `setIcon(parentEl, id)` — Icon registry
- `Platform` — `{ isDesktop, isDesktopApp, isMobile, isMobileApp, isMacOS, isWin, isLinux }`

---

## Require Module Map

Plugins can `require()` these module paths in addition to `'obsidian'`:

### CodeMirror 6

| Module | Exports |
|---|---|
| `@codemirror/view` | `EditorView`, `keymap`, `placeholder`, `ViewPlugin`, `Decoration`, `WidgetType` |
| `@codemirror/state` | `EditorState`, `StateField`, `StateEffect`, `RangeSet`, `Text`, `EditorSelection` |
| `@codemirror/language` | `syntaxTree`, `syntaxHighlighting`, `foldGutter`, `LanguageSupport`, `StreamLanguage` |
| `@codemirror/commands` | `history`, `historyKeymap`, `indentMore`, `indentLess` |

### Lezer

| Module | Exports |
|---|---|
| `@lezer/common` | `NodeType`, `NodeSet`, `Tree`, `TreeCursor`, `Input`, `parseMixed` |
| `@lezer/lr` | `LRParser`, `ContextTracker` |
| `@lezer/highlight` | `HighlightStyle`, `tags`, `classHighlightStyle` |

These are stubs that prevent crashes — full module implementations that wire to Jasper's actual CodeMirror bundles are follow-on work.

---

## Enable-State Persistence

Jasper stores plugin enable/disable state in two files under `.jasper/`:

### `community-plugins.json`
A JSON array of enabled community plugin ids:

```json
["dataview", "templater"]
```

### `core-plugins.json`
A JSON object mapping core plugin id → enabled boolean:

```json
{
  "backlinks": true,
  "search": true,
  "daily-notes": true,
  "audio-recorder": false
}
```

Core plugin ids with shipped defaults that are **absent** from the file get their default injected at load time. Unknown ids (from a newer Jasper version) are preserved through round-trip.

---

## Forward & Backward Compatibility

### Manifest Forward-Compat

The `PluginManifest` struct in Rust uses `#[serde(flatten)]` to preserve unknown keys through deserialize→serialize round-trips. A manifest with a new key from a future version won't lose it when the manifest is re-read and re-written.

### Plugin API Stability

Jasper's Plugin/Component API surface mirrors Obsidian's documented methods. We aim for:
- **Backward compat**: Obsidian plugins that use documented APIs should load without modification
- **Forward compat**: Unknown manifest fields and enable-state keys are preserved
- **Defensive stubs**: Missing app subsystems (metadata cache, workspace, etc.) return safe defaults rather than throwing, so plugins that query optional data don't crash

### Planned Extensions

Jasper may add its own API methods (prefixed or namespaced) in future releases. These will be documented separately and won't conflict with Obsidian-compatible method names.

### Deprecations (Obsidian 1.15–1.16)

Obsidian 1.15–1.16 deprecated several legacy monkey-patches and helper methods that Jasper intentionally does **not** polyfill:
- `Array.prototype.contains` / `String.prototype.contains` (1.15.1) — use standard `Array.prototype.includes` / `String.prototype.includes`.
- `Node.prototype.instanceOf` / `UIEvent.prototype.instanceOf` (1.16.0) — use standard JavaScript `instanceof`.

### Security

- Plugins run at the same privilege level as Jasper's own frontend code (Tauri webview origin)
- Only plugins the user explicitly enabled in Settings are loaded
- Community plugin enable-state from synced vaults is **never auto-loaded** without per-device consent **and** a matching TOFU SHA-256 hash of `main.js` (revoked on uninstall). The loader receives `main.js` from `read_trusted_plugin_main`, which hashes the exact bytes it returns, and a plugin folder must be named exactly its manifest `id`
- If a trusted plugin's `main.js` changes (e.g. a sync pulls an update) it stops loading and the user is told it changed; toggling it off and on in Settings re-trusts the new code
- Catalog installs (Settings > Community plugins > Browse) refuse versions on Obsidian's `community-plugin-deprecation.json`. Before trusting, they warn when `main.js` requires modules Jasper cannot provide (Node/Electron) or the manifest is `isDesktopOnly`. Check for updates also flags installed plugins Obsidian deprecated or removed from its registry. See [PLUGIN.md §6](./PLUGIN.md#6-pulling-from-obsidians-community-plugin-marketplace)
- Re-installing or overwriting a plugin quarantines any pre-existing `data.json` to `data.json.bak` and validates nested filenames against Windows reserved/ADS/traversal rules
- Icon, command, listener, and property-type registries use null-prototype maps (`Object.create(null)`) so plugin-supplied keys (`__proto__`, `constructor`, `toString`) cannot collide with `Object.prototype`
- Plugin CSS is scoped to the plugin id, sanitized against `@import` and remote `url(...)` / `image-set(...)` (including CSS escape sequences), and auto-removed on unload
- `loadMermaid()` and reading-view Mermaid/Pele rendering sanitize generated SVG output through `DOMPurify` (SVG profile) with clickable links and external images disabled

---

## Known Inconsistencies with Obsidian

While Jasper targets Obsidian's plugin API surface (`apiVersion` `'1.16.0'`), several runtime and API differences remain. See [PLUGIN.md](./PLUGIN.md) for the full side-by-side comparison against Obsidian 1.15.1–1.16.0.

| Area | Obsidian Behavior | Jasper Behavior / Gap |
|---|---|---|
| **Config dir & `manifest.dir`** | `.obsidian/plugins/<id>/`; `manifest.dir` is vault-relative (`.obsidian/plugins/<id>`). | `.jasper/plugins/<id>/`; `manifest.dir` is an absolute filesystem path populated by `list_plugins`. |
| **Manifest validation** | Requires valid `id` and string `name`; `version`, `author`, `description`, `minAppVersion` are optional/nullable. | Same required fields (`id`, `name`), plus the plugin folder name must equal `id`. |
| **Node.js / Electron `require()`** | Desktop Obsidian falls back to Electron/Node `require(pkg)` (`fs`, `path`, `child_process`, `electron`, etc.). | No Node.js or Electron runtime (Tauri webview). Only `'obsidian'` and the 7 stubbed `@codemirror/*` / `@lezer/*` modules resolve; anything else throws. |
| **CodeMirror 6 & Lezer** | Exposes live CM6/Lezer instances (`13` modules + `12` deprecated aliases) wired to the active editor. | Exposes no-op stubs for 7 CM6/Lezer packages (`registerEditorExtension` stores extensions in an array without attaching them to Jasper's CM6 editor). |
| **DOM prototype helpers** | Polyfills `HTMLElement.prototype.empty()`, `createEl()`, `createDiv()`, `createSpan()`, `addClass()`, `removeClass()`, `setText()`, `detach()`, etc. | Polyfilled by `src/js/obsidian/dom.js`, installed lazily on the first plugin load (vaults without plugins never touch the prototypes). Helpers are non-enumerable and skip any name already defined. `setText`/`createEl({ text })` use `textContent`, never HTML. `instanceOf` and `contains` monkey-patches are not provided (deprecated in Obsidian). |
| **`requestUrl()` / `request()`** | Runs via Electron main-process `net.request` (bypasses browser CORS; returns `arrayBuffer` and `headers`). | Routes through Rust `plugin_request_url` (`ureq`, HTTP/HTTPS only, 5 MB cap, 30 s timeout) to bypass webview CORS while keeping `connect-src` locked down; returns `{ status, headers, text, json, arrayBuffer }` and throws on `>= 400` unless `throw: false` (`request()` returns `text`). |
| **`app.workspace` & Views** | Full pane/leaf/tab tree, `MarkdownView` (`editor`, `file`, `getViewData`), `ItemView` (`containerEl`, `contentEl`), and `WorkspaceLeaf`. | `Workspace` extends `Events` (`'property-menu'` etc. supported), while leaf/active-file hooks (`_getLeavesOfType`, `_getActiveFile`, `_getActiveViewOfType`, `_getLeaf`, `_getRightLeaf`) fall back to no-op stubs returning `[]` or `null`; `MarkdownView`, `ItemView`, and `WorkspaceLeaf` are minimal class stubs. |
| **`app.metadataCache` & `fileManager`** | Live frontmatter/link/tag cache with events and `processFrontMatter` YAML mutation. | `_metadataGetCache`, `_metadataResolveLink`, `_metadataGetBacklinks` fall back to empty/null stubs; `fileManager.createNewNote` and `trashFile` (resolving `boolean`) are wired, while `fileManager.processFrontMatter` is a no-op stub; `htmlToMarkdown` delegates to `window.JasperTurndown` when loaded. |
| **`Plugin.addCommand()`** | Prefixes `command.id` with `<id>:` and `command.name` with `<name>: `; supports all callback kinds and `hotkeys`. | Same prefixes; `callback` and `checkCallback` supported; editor callbacks hidden; `hotkeys` not bound. |
| **`Plugin.registerMarkdownCodeBlockProcessor()`** | `handler(source, el, ctx)` receives a container `div` to populate and supports `sortOrder`. | Same container contract; `sortOrder` ignored; `ctx.getSectionInfo()` returns `null`. |
| **`Plugin.registerBasesView()`** | Takes `(viewId, registration)`. | Takes `(ctor)` and delegates to `app.viewRegistry.registerBasesView(ctor)`. |
| **`Plugin.registerGlobalFunc()` / `registerInstanceFunc()`** | `registerGlobalFunc(fn)` uses `fn.name`; `registerInstanceFunc(type, fn)` attaches to a type. | `registerGlobalFunc(name, fn)` sets `window[name]` (prior value restored on unload); `registerInstanceFunc(name, fn)` sets `this[name]`. |
| **Ribbon** | Left and right ribbons; Lucide icon set bundled. | One left rail; only `addIcon()`-registered ids render, else a letter fallback. |
| **Lifecycle & CSS order** | `plugin.load()` runs before `plugin.loadCSS()`; `onUserDisable()` does not exist; `onExternalSettingsChange()` fires on `data.json` changes. | `loadCSS()` runs before `load()` and sanitizes remote `@import`/`url(...)`; `onUserDisable()` is a Jasper extension; `onExternalSettingsChange()` is not yet wired. |
| **UI & Utility exports** | Exports 160+ symbols including `SettingGroup`, `ConfirmationModal`, `moment`, `parseYaml`/`stringifyYaml`, `SecretStorage`, `FuzzySuggestModal` filtering UI, `loadMermaid`, `loadPixi`, and interactive `Menu`. | Exports `SettingGroup`, `SearchComponent`, `ConfirmationModal`, `prepareSimpleSearch`, diacritic/transliteration-folded `prepareFuzzySearch`, `loadMermaid` (Pele-backed), `loadPixi` (`null` — Canvas 2D graph), and `registerPropertyType`; `FuzzySuggestModal`/`SuggestModal` expose `inputEl` without a built-in picker list; `Menu.showAtPosition()` logs to console; `moment` and `parseYaml`/`stringifyYaml` are not exported. |
