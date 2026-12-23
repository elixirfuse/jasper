# Jasper Slash Commands

Jasper's **Slash Commands** core plugin lets users trigger any available Command Palette command directly from the CodeMirror 6 editor by typing `/`. It shares the Command Palette's command catalog, diacritic-folded fuzzy matcher, live hotkey registry, and MRU recency store while keeping editor integration, multi-pane ownership, and floating-window behavior self-contained.

---

## Overview

- **Core plugin ID**: `slash-commands` (disabled by default in [src-tauri/src/plugins/state.rs](../src-tauri/src/plugins/state.rs) and [src/js/settings_panels/core_plugins.js](../src/js/settings_panels/core_plugins.js)).
- **Live toggleable**: Enabling or disabling **Slash commands** in **Settings → Core plugins** takes effect immediately without restarting; `syncSlashCommandsUi()` closes any open popover when turned off.
- **No dedicated settings tab**: Like Obsidian, Slash Commands mirrors the Command Palette's command list, hotkey bindings, and recency ordering with zero extra per-plugin settings.
- **Multi-pane & floating-window safe**: Every mounted CM6 leaf receives its own `createSlashSuggestHooks(leafId)` binding while sharing one active popover DOM element and closing cleanly on tab switch, blur, unmount, or Escape.

---

## Architecture & How It Works

```text
CodeMirror 6 EditorView (focused, collapsed selection)
   │
   ├─► slash-suggest-ext.js (ESM inside cm-editor.bundle.js)
   │      ├── Prec.highest keymap: ArrowUp/Down, Ctrl-p/n, PageUp/Down, Home/End, Enter, Tab, Escape
   │      ├── updateListener: computes userEdit (`input` / `delete`) + Lezer `_CODE_NODE` guard
   │      └── blur / scrollDOM scroll / ViewPlugin destroy hooks
   │
   └─► slash_commands.js (classic global controller)
          ├── Gate: isSlashCommandsEnabled() && view.hasFocus && !inCode && sel.empty
          ├── Trigger: matchSlashTrigger(line, col)  ──►  /(^|\s)\/([^\s\/]*)$/
          ├── Initial open requires `userEdit === true` (ignores setDoc / cursor motion)
          ├── Catalog & Ranking (modals_switcher.js):
          │      ├── getAvailableCommands({ includeUnimplemented: false })
          │      ├── fuzzyMatchWithRanges(query, label)  [foldTextWithMap]
          │      ├── MRU recency (`localStorage['jasper.recent-commands']`, max 100)
          │      └── getCommandHotkeys(cmd)
          ├── Popover DOM: `.suggestion-container.slash-command-suggest` (`role="listbox"`)
          │      ├── `": "` prefix split (`.suggestion-prefix`) + `.suggestion-highlight`
          │      ├── mousedown `preventDefault()` (keeps CM6 focus on click)
          │      └── viewport flip/clamp + RTL alignment + scroll-out-of-view close
          └── Execution: close popover ─► delete `[from, to]` ─► record MRU ─► dispatch
                 ├── plugin command (`app.commands.executeCommandById` / `_pluginCommands`)
                 └── built-in command (`handleAction` ─► `actions_extra.js` ─► `editor_commands.js`)
```

### 1. CM6 Extension Boundary ([src/js/editor/slash-suggest-ext.js](../src/js/editor/slash-suggest-ext.js))
The CodeMirror 6 wrapper ([cm-editor.js](../src/js/editor/cm-editor.js)) is bundled into [cm-editor.bundle.js](../src/vendor/cm-editor.bundle.js), whereas Jasper's UI controllers run as plain classic scripts. `slashSuggestExtension(hooks)` bridges the two cleanly:
- **`Prec.highest` keymap**: Intercepts `ArrowUp`, `ArrowDown`, `PageUp`, `PageDown`, `Home`, `End`, `Ctrl-n`, `Ctrl-p`, `Enter`, `Tab`, and `Escape` only when `!view.composing && hooks.isOpen(view)` is true. Leaving `view.composing` guarded prevents breaking CJK/dead-key IME composition.
- **Update metadata**: Listens for `docChanged || selectionSet || focusChanged` and computes:
  - `userEdit`: true only when a transaction in the update is tagged `input` or `delete`.
  - `inCode`: true when `syntaxTree(state).resolveInner(sel.head, -1)` has an ancestor matching `/^(InlineCode|FencedCode|CodeBlock|CodeText|CodeMark)$/`.
- **Lifecycle DOM hooks**: Forwards `blur`, passive `view.scrollDOM` `scroll` events, and `ViewPlugin.destroy()` so the popover never lingers detached or orphaned.

### 2. Trigger Matching, Popover & Lifecycle ([src/js/editor/slash_commands.js](../src/js/editor/slash_commands.js))
- **Trigger regex**: `/(^|\s)\/([^\s\/]*)$/` tested against the current line up to the caret (`line.text.slice(0, col)`).
  - Matches `/` at line start or immediately after whitespace (`hello /bold`).
  - Rejects mid-word slashes (`foo/bar`, `https://`), double slashes (`//`), sub-paths (`/a/b`), and queries terminated by whitespace (`/bold `).
- **Open vs. update semantics**:
  - If the popover is closed, it opens **only** when `info.userEdit` is true. Programmatic `setDoc('/bold')` calls or moving the caret onto an existing `/bold` token never pop open the menu unexpectedly.
  - Once open for a `view`, subsequent edits and backspace updates keep refreshing the matched query, clamping or preserving the selected command when the query is unchanged, and auto-closing immediately if 0 commands match.
- **Popover interaction & accessibility**:
  - Uses `role="listbox"`, `aria-label` (`slash_commands.listbox_label`), `aria-activedescendant`, and `role="option"` with `aria-selected`.
  - Attaches `mousedown` `e.preventDefault()` on the container so clicking an item executes without blurring CM6 first.
  - `mousemove` updates the hovered row's `.is-selected` state without calling `scrollIntoView`, while keyboard navigation (`ArrowUp`/`ArrowDown` wrap-around, `Ctrl-p`/`Ctrl-n`, `Home`/`End`, `PageUp`/`PageDown`) scrolls `block: 'nearest'`.
- **Positioning**: Reads `view.coordsAtPos(from)` and `view.coordsAtPos(to)`, closes if the trigger scrolls outside `view.scrollDOM`, places the popover 5px below the line (flipping above when bottom space is insufficient), clamps within an 8px viewport margin, aligns right in RTL mode, and tracks `window` `resize` while open.

### 3. Shared Command Catalog, Fuzzy Ranking & Execution
[modals_switcher.js](../src/js/ui/modals_switcher.js) exposes shared helpers used by both the Command Palette (`#command-palette-modal`) and Slash Commands:
- **`getAvailableCommands({ includeUnimplemented })`**:
  - Translates static `COMMANDS` from [data.js](../src/js/core/data.js) via `I18n.t("commands." + id)`.
  - Appends enabled core-plugin commands (Publish, Note Composer, Unique Note, Random Note, Web Viewer).
  - Appends live community plugin commands from `window._pluginCommands`, gating on `app.commands.isCommandAvailable(id)` / `checkCallback(true)` so unavailable commands are hidden.
  - Excludes unimplemented (`id === null`) entries when `includeUnimplemented` is `false`.
- **Fuzzy matching & highlighting**: `fuzzyMatchWithRanges(query, label)` folds accents and Latin transliterations via `foldTextWithMap` ([text_fold.js](../src/js/core/text_fold.js)), scores contiguous substrings and word-boundary subsequence hits, and maps matched character spans back to original string indices. `highlightRangesHtml` escapes every segment with `_escapeHtml` before wrapping matches in `<span class="suggestion-highlight">`.
- **Prefix & hotkey rendering**: Labels containing `": "` (e.g. `Publish: Publish changes...` or plugin commands) split into `<span class="suggestion-prefix">` + command name with shifted highlight ranges. Hotkeys come from `getCommandHotkeys(cmd)`, reading live bindings from `state.hotkeys` and respecting explicit unbinds in `DEFAULT_HOTKEYS`.
- **MRU ordering**: `recordRecentCommand(cmdId)` stores up to 100 command IDs in `localStorage['jasper.recent-commands']`. With an empty query (`/`), suggestions sort by MRU rank first and alphabetically second; with a non-empty query, fuzzy score ranks first with MRU and alphabetical tie-breakers.
- **Execution sequence**: `_executeSelected(idx)` closes the popover **first**, verifies the CM6 view is still connected, sets `state.workspace.activeLeafId = leafId`, deletes `[from, to]`, focuses CM6, records the command in MRU, and dispatches through `window.__pluginApp.commands.executeCommandById`, `window._pluginCommands`, or `handleAction(cmd.id, null)`. Closing first ensures view-switching commands (e.g. toggling Reading view) never tear down an open popover mid-flight.

### 4. Built-in Editor Commands ([src/js/editor/editor_commands.js](../src/js/editor/editor_commands.js))
To make `/` immediately productive alongside workspace commands, Jasper includes built-in formatting and block-insertion commands routed through `handleExtraAction()` ([actions_extra.js](../src/js/ui/actions_extra.js)):

| Command ID | Behavior |
| --- | --- |
| `toggle-bold`, `toggle-italic`, `toggle-strikethrough`, `toggle-highlight`, `toggle-code`, `toggle-comment` | Wraps or toggles `**`, `*`, `~~`, `==`, `` ` ``, `%%` via `wrapSelection()` |
| `set-heading-1`, `set-heading-2`, `set-heading-3` | Replaces or toggles `# `, `## `, `### ` across selected lines |
| `toggle-blockquote`, `toggle-bullet-list`, `toggle-numbered-list` | Toggles/converts `> `, `- `, or `1. …` prefixes across selected lines |
| `toggle-checklist` | Cycles plain/bulleted/numbered lines → `- [ ] `, `- [ ] ` ↔ `- [x] ` |
| `insert-callout` | Inserts `> [!note]\n> ` (or wraps selected lines inside a note callout) |
| `insert-code-block`, `insert-math-block` | Inserts fenced ```` ```\n...\n``` ```` or `$$\n...\n$$` with caret inside |
| `insert-table` | Inserts a 2-column Markdown table and selects `Column 1` |
| `insert-horizontal-rule` | Inserts `---\n` |
| `insert-footnote` | Scans `/\[\^(\d+)\]/g` for next index, inserts `[^N]` and appends `\n\n[^N]: ` |
| `insert-wikilink`, `insert-link` | Inserts `[[...]]` or `[...](...)` with smart caret placement |
| `insert-current-date`, `insert-current-time` | Inserts local `YYYY-MM-DD` or `HH:MM` |

The block inserts (callout, code block, math block, table, horizontal rule) add line breaks around the block when the caret is on a line with text, and a blank line where the line above would otherwise join it (`_blockPads`).

---

## Comparison with Obsidian

| Aspect | Obsidian (`slash-command`) | Jasper (`slash-commands`) |
| --- | --- | --- |
| **Plugin ID & default** | `slash-command`, default **off**, no settings tab | `slash-commands`, default **off**, no settings tab; Obsidian importer maps `slash-command` → `slash-commands` ([obsidian_import.rs](../src-tauri/src/obsidian_import.rs)) |
| **Trigger pattern** | `/(^\|\s)\/([^\s\/]*)$/` on collapsed selection while focused | Same regex, collapsed selection, focused editor |
| **User-edit gate** | Opens only on user `input` / `delete` transactions; ignores programmatic doc changes & cursor movement | Same (`tr.isUserEvent("input") \|\| tr.isUserEvent("delete")`) |
| **Code block guard** | Triggers inside code blocks unless closed by query mismatch | Suppressed inside Lezer `InlineCode` / `FencedCode` / `CodeBlock` / `CodeText` / `CodeMark` nodes |
| **Empty results** | Auto-closes popover when 0 suggestions match; re-opens on Backspace | Same |
| **Command catalog** | Shares Command Palette `listCommands()`, honoring `checkCallback(true)` | Shares `getAvailableCommands({ includeUnimplemented: false })`, honoring `isCommandAvailable` / `checkCallback(true)` |
| **Ordering & recency** | Pinned commands first, then alphabetical + `recent-commands` MRU (`localStorage`, max 100) | `jasper.recent-commands` MRU (`localStorage`, max 100) + alphabetical; fuzzy score first when filtering |
| **Keyboard navigation** | `ArrowUp`/`ArrowDown` (wrap), `Ctrl-P`/`Ctrl-N`, `PageUp`/`PageDown`, `Home`/`End`, `Enter`, `Escape`; ignores IME composing | Same, plus **`Tab`** acceptance (prevents accidental indentation while menu is open) |
| **Mouse interaction** | `mousedown` `preventDefault()`, hover selection without scroll, click executes | Same |
| **Markup & classes** | `.suggestion-container`, `.suggestion`, `.suggestion-item.mod-complex`, `.suggestion-prefix`, `.suggestion-highlight`, `<kbd class="suggestion-hotkey">` | Matching Obsidian class structure inside `.slash-command-suggest`, styled with Jasper CSS variables |
| **Execution order** | Close popover → delete `[start, end]` → execute command | Close popover → focus & set `activeLeafId` → delete `[from, to]` → record MRU → execute command |
| **Multi-pane & floating windows** | Per-editor `EditorSuggest` instance | Per-leaf `createSlashSuggestHooks(leafId)` hooks; floating windows load `getCorePlugins()` at boot |

### Intentional Differences & Current Gaps
- **Code-fence suppression**: Jasper intentionally suppresses `/` inside inline code and fenced code blocks so typing file paths or URLs in code snippets never steals `Enter` or `Tab`.
- **`Tab` acceptance**: Jasper accepts the highlighted command on `Tab` in addition to `Enter`, avoiding unwanted `indentWithTab` changes while the slash menu is active.
- **Command Palette parity gaps**: Obsidian's Command Palette supports pinned commands (`.suggestion-flair` pin icon) and `editorCallback` / `editorCheckCallback` on plugin commands; Jasper currently uses MRU recency without pinned command UI and executes plugin `callback` / `checkCallback` commands.

---

## Developer Extension Guide

1. **Adding a new built-in command**:
   - Implement the handler in [src/js/editor/editor_commands.js](../src/js/editor/editor_commands.js) (for CM6 edits) or [src/js/ui/actions.js](../src/js/ui/actions.js) / [src/js/ui/actions_extra.js](../src/js/ui/actions_extra.js) (for workspace/UI actions).
   - Add `{ label, shortcut, id }` to `COMMANDS` in [src/js/core/data.js](../src/js/core/data.js). Commands with `id: null` are excluded from Slash Commands automatically.
   - Add `"commands.<id>"` to **all 16** locale files in `src/js/translations/`.
   - Optionally register a default binding in [src-tauri/src/hotkeys/mod.rs](../src-tauri/src/hotkeys/mod.rs); `getCommandHotkeys()` picks up live rebinds and explicit unbinds automatically.
2. **Plugin commands**:
   - Community plugins calling `this.addCommand({ id, name, callback })` or `checkCallback(checking)` appear in Slash Commands automatically whenever `checkCallback(true)` returns truthy.
3. **Theming**:
   - All popover styles live under `.suggestion-container.slash-command-suggest` in [src/styles/components.css](../src/styles/components.css) and read `--popover`, `--popover-foreground`, `--border`, `--active-bg`, `--text`, `--text-muted`, `--accent-text`, `--secondary`, and `--shadow-md`.

---

## Files & Module Map

| File | Role |
| --- | --- |
| [src/js/editor/slash-suggest-ext.js](../src/js/editor/slash-suggest-ext.js) | CM6 `Prec.highest` keymap, `userEdit` + Lezer code-node update listener, blur/scroll/destroy hooks |
| [src/js/editor/cm-editor.js](../src/js/editor/cm-editor.js) | Mounts `slashSuggestExtension(slashSuggest)` in `baseExtensions()` |
| [src/vendor/cm-editor.bundle.js](../src/vendor/cm-editor.bundle.js) | Rebuilt esbuild IIFE editor bundle (`npm run build:editor`) |
| [src/js/editor/slash_commands.js](../src/js/editor/slash_commands.js) | Core plugin gate, trigger matcher, fuzzy + MRU suggestion ranking, popover UI, positioning, and execution |
| [src/js/editor/editor_commands.js](../src/js/editor/editor_commands.js) | Built-in Markdown formatting, heading/list toggles, and block/snippet insertion commands |
| [src/js/ui/modals_switcher.js](../src/js/ui/modals_switcher.js) | Shared `getAvailableCommands`, `fuzzyMatchWithRanges`, `highlightRangesHtml`, `getCommandHotkeys`, MRU helpers |
| [src/js/core/data.js](../src/js/core/data.js) | Built-in `COMMANDS` catalog |
| [src/js/ui/actions_extra.js](../src/js/ui/actions_extra.js) | Forwards editor command actions to `handleEditorCommand()` |
| [src/js/editor/editor_ui.js](../src/js/editor/editor_ui.js) | Passes `createSlashSuggestHooks(leafId)` on mount; closes popover on doc swap / unmount |
| [src/js/core/events.js](../src/js/core/events.js) | Gives open Slash Commands popover Escape priority before closing modals |
| [src/js/settings_panels/settings_ui_plugins.js](../src/js/settings_panels/settings_ui_plugins.js) | Calls `syncSlashCommandsUi()` when toggling `slash-commands` in Core Plugins |
| [src/js/core/main.js](../src/js/core/main.js) | Syncs `syncSlashCommandsUi()` on boot and loads `corePluginStates` in floating windows |
| [src/index.html](../src/index.html) | Loads `editor_commands.js` and `slash_commands.js` in global script order |
| [src/styles/components.css](../src/styles/components.css) | `.suggestion-container.slash-command-suggest` and `.suggestion-*` theme rules |
| `src/js/translations/*.js` | Localized `commands.*` and `slash_commands.listbox_label` strings across all 16 locales |
| [src-tauri/src/plugins/state.rs](../src-tauri/src/plugins/state.rs) | `CORE_PLUGIN_DEFAULTS` entry `("slash-commands", false)` |
| [src-tauri/src/obsidian_import.rs](../src-tauri/src/obsidian_import.rs) | Maps Obsidian `"slash-command"` → `"slash-commands"` on vault import |
| [src/tests/slash-commands-headless.html](../src/tests/slash-commands-headless.html) | Headless test fixture driving the real CM6 bundle and classic controllers |
| [src/tests/slash-commands-headless.spec.js](../src/tests/slash-commands-headless.spec.js) | Playwright suite covering gating, trigger boundaries, fuzzy/XSS/hotkeys, keyboard/mouse nav, commands, MRU, viewport flip |

---

## Building & Testing

```bash
# Rebuild the CodeMirror 6 bundle after editing slash-suggest-ext.js or cm-editor.js
npm run build:editor

# Run the dedicated Slash Commands Playwright suite
npx playwright test src/tests/slash-commands-headless.spec.js

# Run the entire Playwright headless test suite
npm test
```
