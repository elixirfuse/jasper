# Jasper Plugin API

Jasper's plugin API is **Obsidian-compatible** — community plugins written for Obsidian's `Plugin` and `Component` classes should load and run with minimal or no modification.

Obsidian ground truth for this file is [docs.obsidian.md](https://docs.obsidian.md), checked 2026-12-12. Its text is proprietary, so no copy is in this repository; `scripts/scrape_obsidian_docs.py` writes a local, gitignored one to `.agents/skills/obsidian-api/docs/`. Keep the parity snapshot section below in sync with it after every refresh.

## Table of Contents

- [Quick Start](#quick-start)
- [Manifest Format](#manifest-format)
- [Plugin Lifecycle](#plugin-lifecycle)
- [Component API](#component-api)
- [Plugin API](#plugin-api)
- [App API](#app-api)
- [Obsidian Module Exports](#obsidian-module-exports)
- [User interface support](#user-interface-support)
- [Require Module Map](#require-module-map)
- [Enable-State Persistence](#enable-state-persistence)
- [Forward & Backward Compatibility](#forward--backward-compatibility)
- [Obsidian API parity snapshot](#obsidian-api-parity-snapshot)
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

| Field | Type | Obsidian requires | Jasper requires | Description |
|---|---|---|---|---|
| `id` | string | **Yes** | **Yes** | Unique plugin identifier (e.g. `my-plugin`). Obsidian's community directory additionally requires lowercase letters + hyphens only, no `obsidian` substring, and cannot end with `plugin`; Jasper does not enforce these — any non-empty id whose folder name matches is accepted. |
| `name` | string | **Yes** | **Yes** | Human-readable plugin name |
| `version` | string | **Yes** | No | Semantic version (in Obsidian; treated as optional metadata by Jasper) |
| `author` | string | **Yes** | No | Plugin author name |
| `authorUrl` | string | No | No | URL to the author's website (accepted and preserved) |
| `fundingUrl` | string or object | No | No | Single URL string, or an object of multiple funding URLs (Obsidian docs; accepted and preserved by Jasper) |
| `description` | string | **Yes** | No | Short description of the plugin |
| `minAppVersion` | string | **Yes** | No | Minimum Obsidian API version; a warning is logged when newer than Jasper's `apiVersion` (`1.16.0`) |
| `isDesktopOnly` | boolean | **Yes** | No | If `true`, plugin only loads on desktop (Jasper is desktop-only anyway; catalog installs warn on `isDesktopOnly` plugins) |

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
  → prepare_trusted_plugin(id)        # read main.js + manifest.json, verify both against the pin
  → run main.js                       # as a script from jasper-plugin://, with require('obsidian')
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

Returns the ribbon `<button>`, mounted in Jasper's left rail. Renders bundled Lucide icons (2,184 icons + 325 aliases) and `addIcon()`-registered SVGs via `DOMPurify`; unknown icon ids fall back to the title's first letter. Auto-removed on unload.

#### `addStatusBarItem() → HTMLElement`

Add a div to the status bar.

```js
const el = this.addStatusBarItem();
el.textContent = 'My Plugin loaded';
```

Returns the status bar element. Auto-removed on unload.

#### `addCommand(command) → object`

Register a command (appears in the command palette). The id is namespaced `<pluginId>:<id>` and the display name `<Plugin name>: <name>`, as in Obsidian. `callback`, `checkCallback`, `editorCallback`, and `editorCheckCallback` are all supported; `editor*` callbacks pass `(editor, view)` when a `MarkdownView` editor is active, and commands whose availability checks return `false` are hidden. The `hotkeys` field is not user-rebound yet.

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

#### `registerMarkdownPostProcessor(postProcessor, sortOrder) → function`

Register a post-processor that transforms reading view and page previews after Jasper's built-in post-processors run on the sanitized DOM. Runs in ascending `sortOrder` (default `0`). `ctx` provides `sourcePath`, `frontmatter`, `getSectionInfo(el)`, and `addChild(child)` (unloading tracked `MarkdownRenderChild` instances on re-render). Registering or unloading triggers a debounced re-render of open reading views.

```js
this.registerMarkdownPostProcessor((el, ctx) => {
  // Modify el (the rendered HTML container)
  el.querySelectorAll('.my-custom-class').forEach(span => {
    // transform
  });
}, 10);
```

Returns the post-processor function. Auto-unregistered on unload.

#### `registerMarkdownCodeBlockProcessor(language, handler, sortOrder)`

Shorthand to register a post-processor scoped to a specific code block language. As in Obsidian, the fenced `<pre>` is replaced by a `div.block-language-<lang>` container, which is passed as `el` alongside the full `ctx` and optional `sortOrder`.

```js
this.registerMarkdownCodeBlockProcessor('my-lang', (source, el, ctx) => {
  // Process code block content
}, 10);
```

### Editor Registration

#### `registerEditorExtension(ext)`

Register a CodeMirror 6 extension on all live editor views through Jasper's `pluginCompartment` and dynamically reconfigure open editors. Auto-unregistered and removed from active editors on unload.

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

#### `registerCliHandler(command, description, flags, handler)`

Obsidian's documented signature (since 1.12.2): `description` is the help text, `flags` a `CliFlags` record or `null`, and `handler` receives the parsed CLI data. Arguments are validated (non-empty `command`, object-or-null `flags`, function `handler`), and command ids are global: registering one that is already registered throws, as in Obsidian. The id is freed when the owning plugin unloads.

**Recorded, not dispatched.** Registrations live in `app._cliHandlers`, but jasper's CLI daemon has no JS-side dispatch, so a handler is never invoked today.

#### `registerBasesView(viewId, registration)`

Register a view type for `.base` database views (`registration.factory` is required). Returns `false` for a duplicate id or missing factory.

The view is drawn in the `.base` tab (`src/js/obsidian/bases_host.js`). It gets the real `BasesView` contract: `data` (`BasesQueryResult` with typed `Value`s), `config`, `allProperties`, `onDataUpdated()` after each vault change, and `config.set()` written back to the file. Limits:

- The notes are filtered and formulas worked out in the page (`bases_formula.js`), with a limit on time, steps and size, because the language TaskNotes writes is larger than what `query_base` knows. Jasper's own table still asks Rust, so the two can disagree on a filter Rust does not support.
- Regular expressions that could run for very long (a repeated group with a repeat or branch inside, more than three open-ended repeats, back-references) are refused.
- `getSummaryValue()` always gives `NullValue`. There is no settings UI for a view's `options`, and no picker for the views in a file: a plugin picks one with `setViewState({ type: 'bases', state: { file, viewName } })`.
- Saving a setting writes the whole YAML again, so comments in the file are lost, as in Obsidian.
- Embedded bases (`![[x.base]]`) and base blocks are still drawn by Jasper.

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

Synchronous local cache hydrated from Rust `get_vault_metadata_snapshot` on vault open (`parseYaml` frontmatter + UTF-16 `PosLoc`/`PosSpan` locations for `headings`, `links`, `embeds`, `tags`, `sections`, `listItems`, and `blocks`) and kept fresh via `get_file_cached_metadata` on watcher batches and local saves. Emits `'changed'` and `'resolved'`.

```js
const cache = this.app.metadataCache.getCache('path/to/note.md');
const fileCache = this.app.metadataCache.getFileCache(tFile);

// Resolve a wikilink to a file
const dest = this.app.metadataCache.getFirstLinkpathDest(
  'Target Note',
  'path/to/source.md'
);

// Get backlinks for a file ({ data: Map<string, LinkCache[]> })
const backlinks = this.app.metadataCache.getBacklinksForFile(file);
```

### `app.workspace` — Window Management

`Workspace` extends `Events` (`on`, `off`, `offref`, `trigger`, `tryTrigger`), connected to Jasper's live workspace tree (`workspace_bridge.js`):

```js
// Active file / view / leaves
const file = this.app.workspace.getActiveFile();
const mdView = this.app.workspace.getActiveViewOfType(MarkdownView);
const leaves = this.app.workspace.getLeavesOfType('markdown');
const leaf = this.app.workspace.getLeaf('tab');
const rightLeaf = this.app.workspace.getRightLeaf(false);

// Events: 'file-open', 'active-leaf-change', 'layout-change',
// 'editor-change', 'file-menu', 'editor-menu', 'property-menu'
this.registerEvent(this.app.workspace.on('editor-menu', (menu, editor, view) => {
  menu.addItem(i => i.setTitle('Custom').onClick(() => {}));
}));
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

// Atomically mutate YAML frontmatter using parseYaml / stringifyYaml.
// Rejects, and writes nothing, when the note's properties are not valid YAML.
await this.app.fileManager.processFrontMatter(file, (frontmatter) => {
  frontmatter.status = 'done';
});

// Show Jasper's delete confirmation dialog before trashing
const deleted = await this.app.fileManager.promptForDeletion(file);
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
- `Events` — Event emitter base class (`on`, `off`, `offref`, `trigger`, `tryTrigger`). As in Obsidian, `trigger` isolates each handler: one that throws does not stop the handlers after it or the code that fired the event, and its error is rethrown on a later tick so it still shows up as uncaught. `tryTrigger(ref, args)` takes an `EventRef` and an argument array

### File Types
- `TAbstractFile` — Abstract file base
- `TFile` — Concrete file (has `basename`, `extension`; no `stat` yet — see parity snapshot)
- `TFolder` — Folder (has `children`, `isRoot()`)
- `FileSystemAdapter` — Low-level filesystem adapter

### Settings UI
- `SettingGroup` — Standalone setting section builder (`.setHeading()`, `.addClass()`, `.addSetting()`, `.addSearch()`, `.addSearchControl()`, works outside `SettingTab`)
- `Setting` — Settings item builder (`.setName()` / `.setDesc()` accept strings or `DocumentFragment`; supports `.setId()`, `.setClass()`, `.setHeading()`, `.setDisabled()`, `.addSearch()`, `.addToggle()`, `.addText()`, `.addExtraButton()`, `.addMomentFormat()`, `.addProgressBar()`, etc.)
- `SettingTab` / `PluginSettingTab` / `SettingPage` — Settings tab base class
- `BaseComponent`, `ValueComponent`, `AbstractTextComponent`, `TextComponent`, `SearchComponent`, `TextAreaComponent`, `ToggleComponent`, `DropdownComponent`, `ButtonComponent`, `SliderComponent`, `ColorComponent`, `ExtraButtonComponent`, `MomentFormatComponent`, `ProgressBarComponent`

### Views & Editor
- `View`, `ItemView`, `FileView`, `EditableFileView`, `TextFileView`, `MarkdownView` (`file`, `getViewData()`, `setViewData()`, `getMode()`, `editor`, `previewMode`) — Full view hierarchy. A `TextFileView` shows its unsaved state on the tab, follows renames, gets outside edits through `setViewData(text, false)`, and asks the user when both sides changed. `onUnloadFile()` runs before the next file loads and before `onClose()`
- `WorkspaceLeaf` — Root and sidebar leaf with `getViewState()`, `setViewState()`, `openFile()` (settles when a note's text is loaded; `eState.line` and `eState.subpath` are honored), `detach()`, `getRoot()`, `getContainer()`
- `Editor` — CodeMirror 6 wrapper on `MarkdownView.editor` (`getValue`, `setValue`, `getLine`, `setLine`, `lineCount`, `lastLine`, `posToOffset`, `offsetToPos`, `getCursor`, `setCursor`, `listSelections`, `setSelections`, `somethingSelected`, `getSelection`, `replaceSelection`, `getRange`, `replaceRange`, `transaction`, `wordAt`, `getScrollInfo`, `scrollTo`, `scrollIntoView`, `focus`, `blur`, `hasFocus`, `undo`, `redo`, `exec` (all but the fold commands), `processLines`, `getDoc`, `coordsAtPos`, `posAtCoords`, `cm`)
- `PopoverSuggest`, `AbstractInputSuggest`, `EditorSuggest` — Interactive editor/input autocomplete popovers
- `editorInfoField`, `editorViewField`, `editorEditorField`, `editorLivePreviewField`, `livePreviewState` — Obsidian CM6 `StateField`s synced on editor mount and tab switch

### Modals & Menus
- `Modal` — Base modal with `modalEl`, `titleEl`, `contentEl`, `scope`, `setTitle()`, `setContent()`, `open()`, `close()`, `onOpen()`, `onClose()`
- `ConfirmationModal` & `ConfirmationButton` — Confirmation prompt with `.addClass()`, `.addCheckbox()`, `.addButton()`, `.addCancelButton()`
- `FuzzySuggestModal` & `SuggestModal` — Interactive fuzzy/filtered pickers with keyboard navigation & click selection
- `Menu` & `MenuItem` — Interactive context menu builder (`addItem`, `addSeparator`, `showAtPosition`, `showAtMouseEvent`, `hide`, `close`; checked items show a check mark)

### Markdown & YAML
- `MarkdownRenderer` — Static `render(app, md, el, sourcePath, comp)` and `renderMarkdown(...)`
- `MarkdownPreviewRenderer` — `createCodeBlockPostProcessor()` helper
- `MarkdownRenderChild` — Lifecycle child component bound to a `containerEl` (`extends Component`)
- `getFrontMatterInfo(contents)` — `{ exists, frontmatter, from, to, contentStart }`; the last three are offsets into `contents`, as in Obsidian
- `parseYaml(yaml)` / `stringifyYaml(obj)` — Vendored `js-yaml` with prototype-pollution key stripping (`__proto__`, `constructor`)
- `parseFrontMatterEntries`, `parseFrontMatterEntry`, `parseFrontMatterStringArray`, `parseFrontMatterAliases`, `parseFrontMatterTags`, `getAllTags` — Frontmatter & tag helpers
- `parseLinktext`, `getLinkpath`, `stripHeading`, `stripHeadingForLink`, `resolveSubpath` — Link path utilities
- `htmlToMarkdown(html)` — HTML→Markdown conversion via `window.JasperTurndown` when loaded
- `sanitizeHTMLToDom(html)` — DOMPurify-sanitized `DocumentFragment` helper

### Search
- `prepareFuzzySearch(query)` / `fuzzySearch(query, text)` / `prepareQuery(query)` → diacritic & Latin-transliteration-folded fuzzy scoring + `renderMatches()` / `renderResults()`
- `prepareSimpleSearch(query)` → whitespace-tokenized, diacritic/transliteration-folded scorer `(text) => { score, matched, matches } | null`
- `sortSearchResults(results)` → sorted array by score descending

### Keyboard
- `Keymap` — Utilities: `isModEvent()` (the pane to open: `'tab'`, `'split'`, `'window'` or `false`), `isModifier()`, `interpret()`, `getModifiers()`, `isEventInsideInput()`
- `Scope` — Keyboard scope with `keys`, `register()` (returns eventRef) / `unregister()`

### Types
- `Pos` — Cursor position `{ line, ch }`
- `Loc` — Location `{ line, col, offset }`

### DOM helpers
Obsidian's DOM prototype helpers and globals are installed when a plugin loads (`src/js/obsidian/dom.js`): `empty`, `detach`, `insertAfter`, `indexOf`, `setChildrenInPlace`, `appendText`, `createEl`/`createDiv`/`createSpan`/`createSvg`, `doc`/`win`, `onNodeInserted`, `getText`/`setText`, `addClass(es)`/`removeClass(es)`/`toggleClass`/`hasClass`, `setAttr(s)`/`getAttr`, `matchParent`, `find`/`findAll`/`findAllSelf`, `getCssPropertyValue`, `isActiveElement`, `show`/`hide`/`toggle`/`toggleVisibility`/`isShown`, `setCssStyles`/`setCssProps`, `innerWidth`/`innerHeight`, `onClickEvent`, delegated `on`/`off` (on elements & `Document`), `String.prototype.contains`, `Array.prototype.contains`; globals `createEl`, `createDiv`, `createSpan`, `createSvg`, `createFragment`, `fish`, `fishAll`, `activeDocument`, `activeWindow`, `sleep`, plus minimal legacy `CodeMirror`/`CodeMirrorAdapter` shims. Helpers never parse HTML.

### Utilities
- `apiVersion` — Emulated Obsidian API version string (`'1.16.0'`)
- `requireApiVersion(version)` — Semver `>=` check against `apiVersion`
- `moment` — Vendored `moment@2.30.1`
- `Notice` — Toast notification (`noticeEl`, `messageEl`, `setMessage()`, `hide()`)
- `debounce(fn, timeout, resetTimer)`: runs after the wait with the latest arguments, never on the first call. `resetTimer` restarts the wait on each call; otherwise the first call sets the deadline. The result has `cancel()` and `run()` (run a pending call now).
- `normalizePath(path)` — Normalize file paths (`''` → `'/'`, NFC normalization)
- `requestUrl(opts)` / `request(opts)` — Rust-proxied HTTP (string or `ArrayBuffer` body, `contentType`, `throw`); `json`, `text` and `arrayBuffer` can be awaited on the returned promise
- `arrayBufferToBase64`, `base64ToArrayBuffer`, `arrayBufferToHex`, `hexToArrayBuffer`, `getBlobArrayBuffer`
- `loadMermaid()` — Lazy-loads Pele (`vendor/pele.min.js`) and resolves a Pele-backed `window.mermaid` compatibility API (`initialize`, `render`, `parse`, `mermaidAPI`) with DOMPurify SVG sanitization
- `loadMathJax()`, `renderMath(source, display)`, `finishRenderMath()`: Jasper's locked-down MathJax
- `HoverPopover`, `PopoverState`, `SecretComponent`, the Bases classes (`BasesView`, `QueryController`, `Value` and its subclasses)
- `loadPdfJs()`, `loadPrism()`, `loadPixi()`
- `addIcon(id, svg)`, `removeIcon(id)`, `getIcon(id)` (DOMPurify-sanitized `SVGSVGElement | null`), `getIconIds()`, `setIcon(parentEl, id)`
- `setTooltip()`, `displayTooltip()`, `getLanguage()`
- `Platform` — `{ isDesktop, isDesktopApp, isMobile, isMobileApp, isMacOS, isWin, isLinux, isSafari }`

---

## User interface support

Checked 2026-12-12 against the twelve pages under [Plugins/User interface](https://docs.obsidian.md/plugins/ui) (local copy: `.agents/skills/obsidian-api/docs/plugins/User interface/`). "Works" means exercised in the real `index.html` in headless Chromium (`src/tests/plugin-wiring-headless.spec.js` and probes), not in the macOS webview.

| Obsidian page | Status | Detail |
|---|---|---|
| Commands | Works | `addCommand` shows in the command palette. Editor callbacks and hotkeys: see [Plugin API](#plugin-api). |
| Ribbon actions | Works | Buttons mount in the left rail. |
| Status bar | Works | `addStatusBarItem()` returns a visible element. |
| Modals | Works | `Modal`, `SuggestModal`, `FuzzySuggestModal`. |
| Context menus | Works | `Menu`, `file-menu`, `editor-menu`. |
| Settings | Works | Imperative `display()` and the 1.13 declarative `getSettingDefinitions()`: controls, `validate`, `visible`, `disabled`, groups, lists, sub-pages, `SettingPage`, `update()`, `refreshDomState()`. Tabs are listed in the Settings sidebar under Community plugins. |
| Views | Works | `registerView` in root tabs and both sidebars; `getLeavesOfType`, `detachLeavesOfType`. |
| Workspace | Partial | `createLeafInParent` ignores `index`. `setGroup` records the group; views are not linked. |
| HTML elements | Works | `createEl` and friends; Obsidian CSS variables are defined for plugin `styles.css` (`styles/themes.css`), and a community theme's values win. |
| Icons | Works | `setIcon` accepts Lucide ids and the older Obsidian ids (`dice`, `documents`, `paste`, ...). |
| Right-to-left | **Not supported** | Jasper has no right-to-left interface language: `--direction` is always `1` and `.mod-rtl` is never set. |

`Notice` stacks in the top right, accepts a `DocumentFragment`, keeps a live `noticeEl`, and closes on click or timeout (`0` stays).

Differences from Obsidian in declarative settings: list rows reorder with up and down buttons, not by dragging; plugin settings are not indexed by the global settings search (rows are not searchable, only the tab name).

Not exercised: `EditorSuggest`, `AbstractInputSuggest`, hover link sources, and the `file`/`folder` path suggestions.

---

## Require Module Map

Plugins can `require()` these module paths in addition to `'obsidian'`:

### CodeMirror 6 & Lezer (Shared Live Bundle Instances)

When `vendor/cm-editor.bundle.js` is loaded, `require()` returns the **exact live module namespaces** used by Jasper's own CM6 editor (so `EditorState`, `StateField`, `Decoration`, `ViewPlugin`, etc. share instance identity):

- Active CM6 packages: `@codemirror/view` (+ `PluginField`), `@codemirror/state`, `@codemirror/text`, `@codemirror/language` (+ `tokenClassNodeProp`: the only token class Jasper's grammar sets is `inline-code`, on an `InlineCodeText` node holding inline code content, which is how Dataview finds `= query` in Live Preview), `@codemirror/commands`, `@codemirror/autocomplete`, `@codemirror/search`, `@codemirror/lint`
- Active Lezer packages: `@lezer/common`, `@lezer/lr`, `@lezer/highlight`
- Deprecated CM6 aliases (warn once per alias): `@codemirror/closebrackets`, `@codemirror/comment`, `@codemirror/fold`, `@codemirror/gutter`, `@codemirror/highlight`, `@codemirror/history`, `@codemirror/matchbrackets`, `@codemirror/panel`, `@codemirror/rangeset`, `@codemirror/rectangular-selection`, `@codemirror/stream-parser`, `@codemirror/tooltip`

### Safe Node Polyfills & Vault-Scoped `fs`

- Pure-JS browser polyfills (`path`, `events` (with Node's module-level `once`/`on`/`setMaxListeners`/`getEventListeners`/`defaultMaxListeners`/`captureRejectionSymbol`), `buffer`, `util`, `url`, `querystring`, minimal `os.platform()`/`EOL`, the restricted `crypto` below, and `node:` prefixes; frozen `process` with `env.NODE_ENV === 'production'` and global `Buffer`/`global`). Zero OS or IPC access.
- `fs`, `fs/promises`, `node:fs`, `node:fs/promises`: strictly confined to the active vault root via `app.vault.adapter`. Paths escaping the vault (`../`, external Unix/Windows paths) throw `EACCES`, except in `existsSync`, which answers `false` as Node's does for anything it cannot reach; sync file I/O (`readFileSync`, `writeFileSync`) throws `ENOTSUP`. The sync lookups `existsSync`, `statSync` and `readdirSync` cannot ask the backend, so they answer from what is already known: visible paths from the in-memory vault file list (current as of the last watcher batch), dot-paths (`.jasper/...`, `.obsidian/...`) from what `vault.adapter`'s own async calls last saw on disk (stat, exists, list, write, mkdir, remove). A dot-path no async call has touched yet reads as missing, so call `fs.promises.stat` / `readdir` on it first. No working corpus plugin relies on them (only Copilot, Git and Claudian call them, and none of those gets that far). `vault.adapter.list(path)` lists one folder from disk (`list_dir`), dot-folders included, at most 10,000 entries.
- **Restricted `crypto`** (`node_crypto.js`): `require('crypto')` / `require('node:crypto')` return a frozen Web-Crypto-equivalent subset: `randomBytes(n[, cb])`, `randomFillSync`, `randomUUID`, `getRandomValues`, `webcrypto` and `subtle`, `timingSafeEqual`, `getHashes`, `createHash` and pure-JS RFC 2104 `createHmac` for `md5`/`sha1`/`sha256`/`sha384`/`sha512`. Ciphers, signing, key objects, KDFs (`pbkdf2`, `scrypt`, `hkdf`), Diffie-Hellman and public/private encryption throw `ERR_NOT_SUPPORTED`.
- **Pure-JS `stream` & bounded `zlib`** (`node_stream.js`, `node_zlib.js`): `Readable`, `Writable`, `Duplex`, `Transform`, `PassThrough`, `pipeline`, `finished`, and async/streaming `gzip`/`gunzip`/`deflate`/`inflate`/`deflateRaw`/`inflateRaw`/`unzip` backed by Web `CompressionStream`/`DecompressionStream` with a 32 MiB default (64 MiB hard) output cap. Sync/brotli zlib methods throw `ERR_NOT_SUPPORTED`.
- **Client-only `http` / `https`** (`node_http.js`): `request`, `get`, `IncomingMessage`, `ClientRequest`, `Agent` backed by Rust `plugin_request_url_stream` / `GateResolver` (32 MiB stream cap, 120 s timeout). `createServer` throws `ERR_NOT_SUPPORTED`.
- **Capability-gated `child_process`** (`node_child_process.js`, `plugin_exec.rs`): async `spawn`, `execFile`, `exec` gated by native Level 3/4 dialogs, outside-vault canonical binary checks, vault-confined `cwd`, allowlisted env, and process-group kill. Sync forms and `fork` throw `ERR_NOT_SUPPORTED`.
- **Narrow safe `electron`** (`node_standins.js::__jasperSafeElectron`): `shell.openExternal` (http/https only via Rust `nav_policy`), `clipboard.readText`/`writeText`, inert `ipcRenderer` (copilot) or throwing (others); `remote`, `webFrame`, `app`, `dialog` are absent.
- **First-class Jasper API (`require('jasper')` / `app.jasper`)**: async, capability-oriented surface in `src/js/plugins/jasper_api.js`:
  - `net.request(opts)` / `net.stream(opts, handlers)` (supports `AbortSignal`)
  - `exec.run(program, args, opts)` / `exec.spawn(program, args, opts)` (argv-array only — rejects `shell: true`; `run` resolves with `signal` set and a null exit code when the process was killed or timed out)
  - `fs.pickFile(opts)` / `fs.pickDirectory(opts)` (returns opaque, revocable handles via native picker; read-only by default, explicit confirm dialog for `writable: true`; a protected folder such as `~/.ssh`, or any folder that contains one, such as `~/.config`, is refused)
  - `compress.gzip/gunzip/deflate/inflate` (bounded output cap)
  - `shell.openExternal(url)` (http/https only), `clipboard.readText/writeText`, `secrets`, `vault`
- **Declarative `manifest.json` `"jasper"` block & isolated Worker runtime**:
  ```json
  {
    "id": "my-worker-plugin",
    "name": "My Worker Plugin",
    "jasper": {
      "apiVersion": "1",
      "runtime": "worker",
      "permissions": { "net": ["api.example.com"], "exec": ["git"], "fs": ["pick-read"] }
    }
  }
  ```
  When `"runtime": "worker"`, `worker_host.js` runs `main.js` inside a dedicated `blob:` Web Worker with no `window`, `document`, or `__TAURI__`. Rust mints an unforgeable capability token (`plugin_mint_worker_token`) kept only on the host side; privileged RPCs enforce `permissions` as a hard default-deny ceiling in Rust (and `vault.*` RPCs require `"vault"` in `permissions.fs`).
  On unload the token is revoked and every `jasper.*` call is refused first; then `onunload()` runs, for 500 ms at most, and the worker is terminated. Save vault files as they change, not in `onunload()`.
- **Blocked modules:** `net`, `tls`, `vm`, `original-fs`, and `@codemirror/collab` throw `JASPER_UNSUPPORTED_MODULE`. `child_process`, `http`, `https`, `electron`, `fs`, and `os` remain flagged in `compat.rs` so pre-trust warnings stay honest.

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

Obsidian 1.15–1.16 deprecated `Node.prototype.instanceOf` and `UIEvent.prototype.instanceOf`; Jasper polyfills both because plugins still call them (use standard `instanceof` in new code). (`String.prototype.contains` / `Array.prototype.contains` are polyfilled alongside DOM helpers because several popular plugins still call them.)

### Security

- Plugins run at the same privilege level as Jasper's own frontend code (Tauri webview origin)
- Only plugins the user explicitly enabled in Settings are loaded
- Community plugin enable-state from synced vaults is **never auto-loaded** without per-device consent **and** a matching TOFU SHA-256 hash of `main.js` and of the permissions the manifest declares (revoked on uninstall). The loader receives both from `prepare_trusted_plugin`, which verifies exactly what it hands out, and a plugin folder must be named exactly its manifest `id`
- If a trusted plugin's `main.js`, or the runtime or permissions in its manifest's `jasper` block, change (e.g. a sync pulls an update) it stops loading and the user is told it changed; turning it back on in Settings asks again, in a native dialog, before the new version is trusted
- Catalog installs (Settings > Community plugins > Browse) refuse versions on Obsidian's `community-plugin-deprecation.json`. The native trust dialog says so when `main.js` requires modules Jasper cannot provide (Node/Electron) or the manifest is `isDesktopOnly`. Check for updates also flags installed plugins Obsidian deprecated or removed from its registry. See [PLUGIN.md §6](./PLUGIN.md#6-pulling-from-obsidians-community-plugin-marketplace)
- Re-installing or overwriting a plugin quarantines any pre-existing `data.json` to `data.json.bak` and validates nested filenames against Windows reserved/ADS/traversal rules
- Icon, command, listener, and property-type registries use null-prototype maps (`Object.create(null)`) so plugin-supplied keys (`__proto__`, `constructor`, `toString`) cannot collide with `Object.prototype`
- Plugin CSS is scoped to the plugin id, sanitized against `@import` and remote `url(...)` / `image-set(...)` (including CSS escape sequences), and auto-removed on unload
- `loadMermaid()` and reading-view Mermaid/Pele rendering sanitize generated SVG output through `DOMPurify` (SVG profile) with clickable links and external images disabled

---

## Obsidian API parity snapshot (2026-12-12)

Ground truth for this section: the local docs snapshot in `.agents/skills/obsidian-api/docs/` (1,260 pages from docs.obsidian.md; newest documented API additions **1.12.2/1.12.3**; refresh with `scripts/scrape_obsidian_docs.py`). The snapshot is the **documented public API** only: some real `obsidian.d.ts` members are undocumented (`metadataCache.getBacklinksForFile`, `Platform.isMobileApp`), so "absent from the snapshot" ≠ "absent from Obsidian". Newest "introduced-in" markers predate jasper's emulated `apiVersion` `'1.16.0'`, and Obsidian 1.15–1.16's documented additions (`onUserEnable`, `onExternalSettingsChange`, `prepareFuzzySearch`, `SettingGroup`, diacritic-folded search) are all present in the snapshot.

### Signature mismatches (breaks Obsidian-authored plugins)

None remaining. `Plugin.registerCliHandler` used to take `(command, handler, completion, condition)`, with args shifted one slot from Obsidian's documented `(command, description, flags: CliFlags | null, handler)`. It now takes the documented signature, validates the arguments, throws on a duplicate command id, and records the registration in an app-wide registry. It is still never dispatched: jasper's CLI daemon has no JS handler bridge. Every other emulated member name and signature checked (`addCommand`, `addRibbonIcon`, `addStatusBarItem`, `addSettingTab`, `registerView`, `registerExtensions`, `registerEditorExtension`, `registerEditorSuggest`, `registerHoverLinkSource`, `registerMarkdownPostProcessor`, `registerMarkdownCodeBlockProcessor`, `registerObsidianProtocolHandler`, `registerBasesView`, `loadData`/`saveData`, `removeCommand`, `onUserEnable`) matches Obsidian's documented signatures.

### Members documented in Obsidian, missing from Jasper

Refreshed on 2026-12-23 against what the 25 most used plugins call (tests: `plugin-top25-*.spec.js`, `plugin-bases-views-headless.spec.js`); everything they call is there except the limits below. Refused on purpose, and also called by them: `net` and `electron`, `window.require` after a plugin has loaded (Editing Toolbar's account login), and `os.userInfo()` (Git then keeps the environment it was given). Earlier refreshed after the `plugin_safety_compatibility` merge — most of the 2026-12-12 morning audit's gaps landed in that branch (`workspace_bridge.js`, hydrated `metadata_cache.js`, editor shim, settings extras, `TFile.stat`, `EditorSuggest`/`parseYaml`/`stringifyYaml`/`moment` exports). What is still absent:

| Class | Documented in Obsidian, absent in Jasper |
|---|---|
| `App` | `lastEvent`. Of the undocumented members, `openWithDefaultApp` and `showInFolder` are left out on purpose (they hand a file to the operating system) (`keymap` tracks the scope stack but does not dispatch keys; `secretStorage` is vault-scoped in the OS keychain, see SECURITY.md) |
| `Vault` | — (`adapter` and `getAllFolders` landed) |
| `Workspace` methods | `getGroupLeaves`, `duplicateLeaf`, `moveLeafToPopout`. `openPopoutLeaf` and `getLeaf('window')` open a tab: plugins cannot open a pop-out. `getLastOpenFiles` lists the paths of all open tabs, active leaf and active tab first; Obsidian orders by recency and includes closed files, which jasper does not track. A leaf is a pane: it stands for the pane's active tab, `setPinned` pins that tab, and `leaf.history` is always empty |
| `Workspace` events | Emitted today: `file-open`, `active-leaf-change`, `layout-change`, `editor-change`, `editor-menu`, `file-menu`, plus `resize` (window resize, sidebar drag or toggle, split drag), `css-change` (every theme or scheme apply, community themes included) and `quit` (from the awaited window-close flush, with the documented `Tasks` argument; queued tasks are awaited for at most 2 s). `editor-paste` and `editor-drop` run before jasper's own handling and stop it with `preventDefault()`; `quick-preview` carries unsaved text; `hover-link` opens a page preview; `url-menu` fires from `handleExternalLinkContextMenu`. `app.internalPlugins` fires `change` and `app.plugins` fires `changed`. Not emitted: `property-menu`, `files-menu`, `window-open`, `window-close`. `css-change` does not fire for an accent change or for a plugin's own `styles.css` loading |
| `MetadataCache` | — (events `changed`/`deleted`/`resolve`/`resolved` all landed) |
| `FileManager` | — (`getAvailablePathForAttachment`, `getNewFileParent` landed; both resolve through `vault.getConfig`, see the config note below) |
| `Menu` | — (`forEvent`, `hide`, `onHide`, `setNoIcon`, `setUseNativeMenu` landed. `forEvent` matches Obsidian: it calls `preventDefault()` and returns one `Menu` per event. `onHide` fires once however the menu closes, including the host context menu dismissing itself. `setUseNativeMenu` is accepted but jasper always renders DOM menus, and `setNoIcon` only matters on the fallback menu: the host context menu shows no icons) |
| `Editor` | — (`exec('toggleFold' \| 'foldAll' \| 'unfoldAll')` landed, with `app.foldManager`. Folds a plugin saves are applied when it asks, not each time the note opens) |
| `ColorComponent` | `getValueHsl`, `setValueRgb`, `setValueHsl` (`getValueRgb` landed) |
| `Modal` | — (`setCloseCallback`, `app`, `containerEl` landed. As in Obsidian, the close callback runs AFTER `onClose()`, not instead of it) |

### Parity positives (verified matches)

- **`Component`** surface is 1:1 with the documented API (load/unload idempotence, LIFO teardown, `register*` family, `addChild`/`removeChild`).
- **`Vault` events work**: the watcher bridge (`src/js/core/listeners.js`) triggers `create`/`modify`/`delete`/`rename` on `app.vault` per file after each change batch.
- **`requestUrl`/`request`** keep the documented request shape (`method`, `headers`, `body`, `contentType`, `throw`) with a Rust proxy standing in for Electron `net.request`. A call rejects with an `Error` when the user blocked the host or refused a connection to this computer or the local network; such a call can wait on a dialog ([PLUGIN_PERMISSIONS.md](PLUGIN_PERMISSIONS.md)).
- **`prepareFuzzySearch`/`prepareSimpleSearch`** implement the 1.15 diacritic/Latin-transliteration folding semantics.
- **Manifest forward-compat**: unknown fields survive round-trips via the Rust `#[serde(flatten)]` catch-all, and `authorUrl`/`fundingUrl` are accepted and preserved.
- **`registerPropertyType`** mirrors the in-memory property-type registry (1.16-era, undocumented in the snapshot; Jasper's variant is also in-memory and unload-cleaned).
- **DOM prototype helpers** cover the documented set (`createEl`, `addClass`, ...), installed lazily on first plugin load.
- **`onUserEnable`** exists in both; **`onExternalSettingsChange`** fires on external `data.json` edits only (the watcher suppresses Jasper's own `write_plugin_data` echoes via `record_write`).
- **`metadataCache` is a real mirror** (hydrated from `get_vault_metadata_snapshot`, incrementally updated via `get_file_cached_metadata` + watcher), not a stub.
- **CM6 extensions are live**: `registerEditorExtension` reconfigures open editors through the shared `pluginCompartment`; plugins get Jasper's actual CM6/Lezer namespaces, not stubs.
- **`editorCallback`/`editorCheckCallback`** commands work against the per-leaf `MarkdownView`/`Editor` instances.
- **`moment`, `parseYaml`, `stringifyYaml`, `EditorSuggest`, and the full Setting component family** are exported (vendored `moment.min.js`, `js-yaml.bundle.js`).
- **Obsidian CSS variable contract** (2026-12-12 UI parity pass): `src/styles/obsidian-compat.css` defines the documented app-side Obsidian custom properties that jasper did not already define, on `body`, in zero-specificity `:where(...)` layers so themes and plugins override freely. Obsidian Publish variables are out of scope. Most values are Obsidian's desktop defaults; three groups are not, and are marked in the file: the scheme primitives (gray ramp and accent, derived from jasper's palette), values with a real jasper equivalent (`--font-text-size` follows the font-size setting, `--scrollbar-*`, `--text-highlight-bg`, and the `--layer-*` z-index stack, which is remapped onto jasper's scale in Obsidian's order), and three names missing from the 1.12.7 reference copy. `--accent-h/s/l` and the `--color-*-rgb` triplets cannot be derived in CSS, so `themes.js::_syncCompatDerivedVars` writes them inline on `<body>` on every theme, scheme and accent change (triplets only for built-in themes). `obsidian-compat-css.spec.js` checks the layer against the docs snapshot. **Limits:** a theme that overrides `--color-base-*` re-derives the compat-defined variables, but NOT jasper's own core names (`--background-primary`, `--text-normal`, ... in `themes.css`), which are still built from jasper's raw palette; and jasper's chrome does not read the component variables (`--tab-*`, `--nav-item-*`, `--titlebar-*`, ...), so a theme setting them restyles plugin UI only.
- **Obsidian structural class hooks** (same pass): jasper's chrome and renderers carry Obsidian's class names alongside jasper's own: `body.mod-macos` / `.mod-windows` / `.mod-linux` and `body.is-focused`; `.workspace-ribbon`, `.titlebar`, `.workspace`/`.mod-root`; sidebars `.mod-sidebar` + `.mod-left`/`.mod-right` + `.mod-left-split`/`.mod-right-split` (with `.is-collapsed` synced to `.collapsed`); `.workspace-tab-header-container`, `.workspace-tab-header` + `.is-active` on tabs; `.nav-files-container`; tree rows `.tree-item-self` + `.nav-file-title`/`.nav-folder-title` with `[data-path]`, `.tree-item-inner` + `.nav-file-title-content`/`.nav-folder-title-content`, and `.is-collapsed`/`.is-selected`/`.is-active` (collapsed also on the `.collapse-icon`); sidebar toolbars `.nav-header` > `.nav-buttons-container`; `.workspace-leaf-resize-handle`; `.view-header`/`.view-header-title` on the per-leaf title bar only (Obsidian hides `.view-header` inside the side splits); `.metadata-container`/`.metadata-property`/`.metadata-property-key`/`.metadata-property-value`; `.status-bar-item`; `.side-dock-ribbon-action` on plugin ribbon buttons. The tree is flat: there is no `.tree-item` wrapper or `.tree-item-children`, so selectors that depend on that nesting do not match.
- **`vault.setConfig('theme' | 'baseFontSize')`** (and `app.setTheme()`) change jasper's own color scheme and editor font size and are kept; the color scheme is app-wide, not per vault. Any other key lasts for the session. `config-changed` fires on `app.vault` for both and for vault settings the user changes.
- **`vault.getConfig` keys read from jasper's settings**: `theme` is `obsidian` (dark), `moonstone` (light) or `system`; `attachmentFolderPath` uses Obsidian's encoding (`/` vault root, `./` the note's folder, otherwise the vault folder), from `attachment_default_location` + `attachment_subfolder_path`; `newFileLocation` is `root` / `current` / `folder` from `default_note_location`, with `newFileFolderPath` from `new_note_folder`.

### versions.json

Obsidian plugins can ship a `versions.json` at the repo root mapping plugin version → minimum app version (fallback lookup when the installed app is older than `manifest.minAppVersion`). Jasper documents the file format but **does not consult it**: the loader warns on `minAppVersion` only. Catalog installs could honor it when picking fallback versions; that is unimplemented.

---

## Known Inconsistencies with Obsidian

While Jasper targets Obsidian's plugin API surface (`apiVersion` `'1.16.0'`), several runtime and API differences remain. See [PLUGIN.md](./PLUGIN.md) for the full side-by-side comparison against Obsidian 1.15.1–1.16.0, and the [parity snapshot](#obsidian-api-parity-snapshot) above for the 2026-12-12 member-level audit against the documented API.

| Area | Obsidian Behavior | Jasper Behavior / Gap |
|---|---|---|
| **Config dir & `manifest.dir`** | `.obsidian/plugins/<id>/`; `manifest.dir` is vault-relative (`.obsidian/plugins/<id>`). | `.jasper/plugins/<id>/`; `manifest.dir` is an absolute filesystem path populated by `list_plugins`. |
| **Manifest validation** | The directory requires `version`, `author`, `description`, `minAppVersion`, and `isDesktopOnly` in addition to `id`/`name`, and applies naming rules to `id` (lowercase + hyphens, no `obsidian` substring, cannot end with `plugin`). | Requires only `id` + `name` (+ folder name = `id`); the other fields are optional and preserved when present. Deliberately lenient so incomplete local plugins still load. |
| **Node.js / Electron `require()`** | Desktop Obsidian falls back to Electron/Node `require(pkg)` (`fs`, `path`, `child_process`, `electron`, etc.). | No Electron/Node runtime. Provides pure-JS polyfills (`path`, `events`, `buffer`, `util`, `url`, `querystring`, minimal `os.platform()`/`EOL`, a Web-Crypto-equivalent `crypto` subset) and vault-scoped async `fs`/`fs/promises` (`EACCES` outside vault, `ENOTSUP` for sync file I/O). `child_process`, `electron`, `net`, `http` throw. |
| **CodeMirror 6 & Lezer** | Exposes live CM6/Lezer instances (`13` modules + `12` deprecated aliases) wired to the active editor. | Exposes shared live CM6/Lezer instances (`11` modules + `12` deprecated aliases; `@codemirror/collab` unsupported) plus `editorInfoField`, `editorViewField`, `editorEditorField`, `editorLivePreviewField`. `registerEditorExtension` updates `pluginCompartment` across open editors. |
| **DOM prototype helpers** | Polyfills `HTMLElement.prototype.empty()`, `createEl()`, `createDiv()`, `createSpan()`, `addClass()`, `removeClass()`, `setText()`, `detach()`, etc. | Polyfilled by `src/js/obsidian/dom.js`, installed lazily on first plugin load: element helpers, `Document.on`/`off`, `Node.onNodeInserted`, `String`/`Array.prototype.contains`, globals `activeWindow`/`activeDocument`/`sleep`. Never parses HTML. |
| **Electron `<webview>`** | Desktop embeds the remote page given in `src` (Smart Connections' story modal). | Never loads a remote page in the app. `createEl('webview')` / `document.createElement('webview')` return a translated placeholder (`dom.js`) whose "Open in browser" button sends an http(s) `src` to `webviewer_open_external` (`nav_policy::classify`, then the OS browser); other schemes disable the button. The address is never set as a `src` attribute. |
| **`requestUrl()` / `request()`** | Runs via Electron main-process `net.request` (bypasses browser CORS; returns `arrayBuffer` and `headers`). | Routes through Rust `plugin_request_url` (`ureq`, HTTP/HTTPS only, 5 MB cap, 30 s timeout) to bypass webview CORS while keeping `connect-src` locked down; returns `{ status, headers, text, json, arrayBuffer }` and throws on `>= 400` unless `throw: false` (`request()` returns `text`). |
| **`app.workspace` & Views** | Full pane/leaf/tab tree, `MarkdownView` (`editor`, `file`, `getViewData`), `ItemView` (`containerEl`, `contentEl`), and `WorkspaceLeaf`. | Wired via `workspace_bridge.js`: `getActiveFile`, `getActiveViewOfType(MarkdownView)` with live `Editor`, `getLeavesOfType`, `getLeaf`, `getRightLeaf`/`getLeftLeaf`, `registerView` (root & sidebar mounting), `getLayout`/`changeLayout`, `leftSplit`/`rightSplit` `toggle`/`expand`/`collapse`, a `file-explorer` leaf, and workspace events (`file-open`, `active-leaf-change`, `layout-change`, `editor-change`, `file-menu`, `editor-menu`). |
| **`app.metadataCache` & `fileManager`** | Live frontmatter/link/tag cache with events and `processFrontMatter` YAML mutation. | Synchronous mirror hydrated from Rust `get_vault_metadata_snapshot` and updated incrementally via `get_file_cached_metadata` + watcher; `fileManager.processFrontMatter` (`parseYaml`/`stringifyYaml`), `renameFile`, `promptForDeletion`, and `trashFile` work. |
| **`Plugin.addCommand()`** | Prefixes `command.id` with `<id>:` and `command.name` with `<name>: `; supports all callback kinds and `hotkeys`. | Same prefixes; `callback`, `checkCallback`, `editorCallback`, and `editorCheckCallback` work; `hotkeys` defaults fire and can be rebound under Settings > Hotkeys (built-in and user bindings win). |
| **`Plugin.registerMarkdownCodeBlockProcessor()`** | `handler(source, el, ctx)` receives a container `div` to populate and supports `sortOrder`. | Same container contract; honors `sortOrder`, `ctx.frontmatter`, `ctx.getSectionInfo()`, and `ctx.addChild()`; re-renders open reading views. |
| **`Plugin.registerBasesView()`** | Takes `(viewId, registration)` and renders the view. | Same signature; drawn in `.base` tabs. No options UI, view picker, summaries, or plugin views in embedded bases ([details](#registerbasesviewviewid-registration)). |
| **`Plugin.registerGlobalFunc()` / `registerInstanceFunc()`** | `registerGlobalFunc(fn)` uses `fn.name`; `registerInstanceFunc(type, fn)` attaches to a type. | `registerGlobalFunc(name, fn)` sets `window[name]` (prior value restored on unload); `registerInstanceFunc(name, fn)` sets `this[name]`. |
| **Ribbon & Icons** | Left and right ribbons; Lucide icon set bundled. | One left rail; bundled Lucide icons (2,184 + 325 aliases) and custom `addIcon()` SVGs render through `DOMPurify`, else a letter fallback. |
| **Lifecycle & CSS order** | `plugin.load()` runs before `plugin.loadCSS()`; `onUserDisable()` does not exist; `onExternalSettingsChange()` fires on `data.json` changes. | `loadCSS()` runs before `load()` and sanitizes remote `@import`/`url(...)`; `onUserDisable()` is a Jasper extension; `vault://plugin-data-changed` triggers `onExternalSettingsChange()` and refreshes open setting tabs. |
| **`Platform.isDesktopApp`** | `true` on desktop (Electron). | Also `true`. Kept deliberately: plugins gate desktop UI on it, and reporting `false` would push them down mobile paths. Electron/Node needs are caught by the `require()` compat scan instead. |
| **`MarkdownRenderer.render()`** | Appends rendered HTML to `el`. | Same; renders through the Rust sanitizer pipeline, plain text if IPC is unavailable. |
| **UI & Utility exports** | Exports 160+ symbols including `SecretStorage` alongside pickers, menus, YAML, and `moment`. | Exports `moment`, `parseYaml`/`stringifyYaml`, `getAllTags`/`parseFrontMatterTags`, `ExtraButtonComponent`/`MomentFormatComponent`/`ProgressBarComponent`, interactive `SuggestModal`/`FuzzySuggestModal`/`Menu`, `Editor`/`EditorSuggest`, `normalizePath` (`/` + NFC), `loadMermaid`/`loadMathJax`/`loadPdfJs`/`loadPrism`/`loadPixi`. `app.secretStorage` is implemented (`SecretStorage` class is not exported). Classes no top-25 plugin asks for are not exported either: `FileManager`, `MarkdownPreviewView`, `MarkdownEditView`, `MenuSeparator`, `WorkspaceTabs`, `WorkspaceContainer`, `WorkspaceRoot`, `WorkspaceSidedock`, `WorkspaceRibbon`, `WorkspaceFloating`, `WorkspaceWindow`, the mobile-only classes, and `iterateRefs`/`iterateCacheRefs`. `Platform.resourcePathPrefix` is missing: Claudian uses it for images anywhere on disk, and jasper serves only files in the vault. |
