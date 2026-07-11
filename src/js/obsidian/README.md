# Obsidian API Shim

This directory contains the split modules of Jasper's Obsidian API compatibility layer.

## Role & Purpose

Jasper supports loading third-party Obsidian plugins without modification. To achieve this, Jasper implements a runtime compatibility layer (shim) that matches Obsidian's official TypeScript/JavaScript API signatures.

When an Obsidian plugin's `main.js` calls:
```javascript
const obsidian = require('obsidian');
```
Jasper's [plugin_loader.js](../plugin_loader.js) intercepts this request and returns the aggregated `window.__obsidianModule` object created by this shim.

## Module Structure

The shim is split into the following files to maintain high readability and keep source files under the 400-line limit:

- **[events.js](events.js)**: Implements the event emission system (`Events` class) and notification displays (`Notice`).
- **[files.js](files.js)**: Implements the virtual file tree representation (`TAbstractFile`, `TFile`, `TFolder`), metadata queries, the core `Vault` controller, and `FileSystemAdapter`.
- **[app.js](app.js)**: Implements the main `App` singleton and workspace dock structure (`WorkspaceRibbon`).
- **[settings.js](settings.js)**: Implements setting tabs (`SettingTab`) and visual control wrappers (`Setting`, `TextComponent`, `ToggleComponent`, etc.).
- **[markdown.js](markdown.js)**: Contains markdown parsing, rendering adapters (`MarkdownRenderer`), frontmatter extractors (`getFrontMatterInfo`), and utility functions.
- **[ui.js](ui.js)**: Implements plugin UI stubs (`Modal`, `Menu`), layout coordinates (`Pos`, `Loc`), and SVG icon registries (`addIcon`, `setIcon`).
- **[hotkeys.js](hotkeys.js)**: Handles keyboard listeners, shortcuts (`Keymap`), and command scopes (`Scope`).

These scripts are loaded globally via `<script>` tags in `index.html` and `plugins-headless.html`, and are aggregated into the module export by the top-level [obsidian.js](../obsidian.js) script.

## Development Guidelines

1. **Maintain Interface Parity**: Do not change class names, function signatures, or returned structures. They must align with the target Obsidian API to prevent runtime crashes in loaded plugins.
2. **Encapsulate Mutations**: Every `Vault` mutation should route through the `api.*` wrappers (found in [api_io.js](../api_io.js)) rather than raw IPC invokes, ensuring single-source-of-truth command shapes.
3. **No Dynamic Loading**: Since the project does not use ES modules, all split files must be loaded via explicit `<script>` tags in the correct dependency order.
