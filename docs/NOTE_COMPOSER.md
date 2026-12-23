# Jasper Note Composer (and Core Plugins Pack)

Jasper's **Note Composer** (`note-composer`, enabled by default) lets users merge notes together cleanly or extract a selected snippet or Markdown heading section into a new or existing note—preserving YAML frontmatter, applying optional composer templates, and updating subpath wikilinks (`#heading`, `^block`) across the vault.

Alongside Note Composer, Jasper ships three companion core plugins that share the `.jasper/` core plugin options architecture (`core-plugin:<id>` panels, per-vault config, and Obsidian vault import):
- **Unique Note Creator** (`unique-note-creator`, default OFF)
- **Random Note** (`random-note`, default OFF)
- **Web Viewer** (`web-viewer`, default OFF)

---

## Features & Architecture

### 1. Note Composer (`note-composer`)

Note Composer supports two merge modes and two extraction workflows:

```text
Single-File Merge (Command Palette / File Tree context menu)
   │
   ├─► startMergeCurrentFile(sourceRelOpt) [note_composer.js]
   │      ├─► openQuickSwitcher({ allowCreate: true, instructions })
   │      │      Enter -> append to picked note
   │      │      Shift+Enter -> prepend (merge at top)
   │      │      Mod+Enter -> force-create target note at query path
   │      ├─► _confirmNoteComposerMerge() [skipped when note_composer_confirm_merge === false]
   │      ├─► Flush active dirty buffer -> api.mergeNotes(..., { singleMode: true, prepend, localNow })
   │      └─► Rust merge_notes -> merge_single_note_at [note_merge.rs]
   │             ├─► File Recovery snapshot (before delete) + record_write watcher suppression
   │             ├─► apply_composer_template_file (optional note_composer_template)
   │             ├─► merge_single_text (YAML frontmatter merge + raw body concat)
   │             ├─► delete_at (trash / system / permanent) + metadata::rewrite_links across vault
   │             └─► MetadataCache update -> JS closes source tabs & _refreshOpenTabsForPath(target)

Extract Selection / Heading (Command Palette / Editor context menu)
   │
   ├─► startExtractHeading() -> findHeadingSectionRange(doc, lineNumber)
   │      └─► Stops at next heading of <= level; ignores `#` lines inside ``` / ~~~ fences
   ├─► startExtractSelection() -> reads CM6 UTF-16 selection (from, to)
   ├─► _runExtractPicker() -> openQuickSwitcher (default target name pre-filled from heading)
   └─► api.extractNoteSection(...) -> Rust extract_section_at [note_extract.rs]
          ├─► utf16_to_byte_offset converts CM6 UTF-16 code units -> UTF-8 byte bounds
          ├─► collect_subpaths scans moved slice vs. remaining source (fence-aware)
          ├─► Rewrites self/moved/stayed `[[#heading]]` / `[[#^block]]` links in destination
          ├─► Applies composer template + merge_single_text into target
          ├─► Replaces extracted range in source with [[target]] / ![[target]] / empty / Markdown link
          └─► rewrite_links_matcher retargets external notes referencing moved headings/blocks
```

#### Single-File Merge vs. Multi-Select Merge
- **Single-file merge** (`merge_notes` with `single_mode: Some(true)`): Combines `target` and `incoming` via `merge_single_text`. Does **not** insert automatic `## <source>` headings, supports both append and `prepend` (`Shift+Enter`), merges YAML frontmatter (target keys win; list values are unioned without duplicates), and applies `note_composer_template` when configured.
- **Multi-select merge** ([src/js/ui/note_merge.js](../src/js/ui/note_merge.js), `merge_notes_at`): Preserved unchanged when merging 2+ notes selected in the file tree, inserting `## <source>` section headings before each merged source body.

#### Template Placeholders & Date/Time Tokens
When `note_composer_template` points to a vault-relative `.md` file, `substitute_composer_template` ([src-tauri/src/commands/templates/engine.rs](../src-tauri/src/commands/templates/engine.rs)) substitutes:
- `{{content}}` — incoming body text (or link-rewritten extracted slice)
- `{{fromTitle}}` — source note title without `.md`
- `{{newTitle}}` — target note title without `.md`
- `{{date:FORMAT}}` / `{{date}}` — formatted using `local_now` (`[year, month, day, hour, minute, second]`) and per-vault `template_date_format` fallback (`YYYY-MM-DD`)
- `{{time:FORMAT}}` / `{{time}}` — formatted using `local_now` and per-vault `template_time_format` fallback (`HH:mm`)

Token replacement (`periodic_notes::format_template_datetime`, the same tokens and `[literal]` escapes as in other templates, see [PERIODIC_NOTES.md](PERIODIC_NOTES.md)) iterates by Unicode scalar (`Vec<char>`) so multi-byte formats (such as CJK date separators) never panic.

#### Subpath Link Retargeting on Extraction (`extract_section_at`)
When extracting a selection from `Source.md` to `Target.md`, Jasper computes three link-retargeting passes outside fenced code blocks:
1. **Inside the extracted slice (destination)**: Self-references to moved subpaths (`[[Source#Moved]]` -> `[[#Moved]]`) shorten to local subpaths; bare local subpaths referencing sections that stayed behind (`[[#Stayed]]`) qualify to `[[Source#Stayed]]`.
2. **Inside the remaining source note**: Bare/self links referencing a moved subpath (`[[#Moved]]` or `[[Source#Moved]]`) rewrite to `[[Target#Moved]]`.
3. **Across other vault notes** (`rewrite_links_matcher`): Links referencing moved subpaths (`[[Source#Moved]]`) rewrite to `[[Target#Moved]]`, while links to stayed subpaths (`[[Source#Stayed]]`) remain untouched.

Target link strings respect the active `use_wikilinks` vault setting (`[[target_link]]`, `![[target_link]]`, or `[Stem](target.md)`).

---

### 2. Companion Core Plugins

#### Unique Note Creator (`unique-note-creator`, default OFF)
- Implemented in [src/js/ui/unique_note.js](../src/js/ui/unique_note.js).
- Generates timestamped note names using `unique_note_format` (default `YYYYMMDDHHmm`) via `dtFormat()`.
- **Collision stepping** (`generateUniqueNoteName`): Checks `existingNames.some(n => n.startsWith(candidate))`. On collision, probes `['m', 'h', 'd', 'w', 'M', 'y']` to find the smallest time unit that changes the formatted stamp and steps forward up to 10,000 steps (returning `null` with an error toast if the format contains no varying time tokens).
- Validates configured `unique_note_folder` and `unique_note_template` existence in `VAULT`, expands `{{title}}`, `{{date:...}}`, and `{{time:...}}`, creates the note, and focuses the end of `.inline-title`.
- `Add unique internal link` (`insertUniqueInternalLink`): Inserts `[[<timestamp>]]` at the cursor or wraps each selected range as `[[<timestamp> <selection>]]`, selecting the generated identifier.

#### Random Note (`random-note`, default OFF)
- Implemented in [src/js/ui/random_note.js](../src/js/ui/random_note.js).
- Picks a random `.md` file from `VAULT`, excluding the currently active note whenever 2 or more markdown notes exist (`pickRandomNote`).
- Accessible from the left ribbon (`#ribbon-random-note-btn`) and the Command Palette (`random-note-open`).

#### Web Viewer (`web-viewer`, default OFF)
- Implemented across [src-tauri/src/webviewer.rs](../src-tauri/src/webviewer.rs), [src-tauri/src/commands/webviewer.rs](../src-tauri/src/commands/webviewer.rs), [src-tauri/src/nav_policy.rs](../src-tauri/src/nav_policy.rs), [src/js/ui/webviewer.js](../src/js/ui/webviewer.js), and [src/js/ui/webviewer_history.js](../src/js/ui/webviewer_history.js).
- Mounts Tauri v2 native child webviews (`wv-<window label>-<leafId>`: labels are app-wide, leaf ids are not) via `Window::add_child` inside `async fn` commands so DOM overlays cleanly trigger an occlusion guard (`MutationObserver` toggling `webviewer_set_visible`) and workspace leaf cloning re-attaches `ResizeObserver` bounds tracking.
- Isolates untrusted web content via `capabilities/default.json` (`"webviews": ["main", "floating-*"]`, granting `wv-*` zero Tauri IPC access) and `classify_for_webview` (blocking `file:`, `javascript:`, `vbscript:`, `data:`, and app-internal origins inside `wv-*`).
- Provides **Reader Mode** (`ureq` 15s timeout / 5 MiB cap + `ammonia` sanitization + `DOMPurify`), **Save to Vault** (`JasperTurndown` conversion with `source:` YAML frontmatter written to `webviewer_markdown_folder`), a persistent **Web History** sidebar view (`webviewer-history`, capped at 1,000 items in `localStorage`), and external `http(s)` link routing from both Live Preview and Reading View (`editor_ui.js`, `webviewer.js`).

---

## Comparison with Obsidian

### Note Composer

| Feature | Obsidian Note Composer | Jasper Note Composer |
| --- | --- | --- |
| **Default enabled state** | Enabled by default | Enabled by default (`note-composer`) |
| **Merge current file** | `Note composer: Merge current file with another file...` | `commands.note-composer-merge-file` + file-tree context menu `Merge entire file with...` |
| **Multi-select merge** | Merges selected files from Files view | Preserved via `merge_notes_at` (adds `## <source>` headings per source) |
| **Extract current selection** | Command palette + editor context menu | `commands.note-composer-extract-selection` + editor context menu (`[data-role="editor-body"]`) |
| **Extract this heading** | Cursor anywhere on heading line; pre-fills modal with sanitized heading | `findHeadingSectionRange` skips fenced code blocks, pre-fills sanitized heading, selects & extracts section |
| **Picker modifiers** | `Shift+Enter` prepend / merge at top; `Mod+Enter` create new note | Matching `Enter` / `Shift+Enter` prepend / `Mod+Enter` create-new + footer hints (`.qs-instructions`) |
| **Subpath wikilink retargeting** | Retargets `#heading` and `^blockid` links across destination, source, and vault | Matching 3-way subpath retargeting outside fenced code blocks (`extract_section_at`) |
| **Template variables** | `{{content}}`, `{{fromTitle}}`, `{{newTitle}}`, `{{date:FORMAT}}`, `{{time:FORMAT}}` | Identical placeholder set in `substitute_composer_template` |
| **Confirmation dialog** | Modal prompt before file merge with *"Do not ask again"* checkbox | Matching `#note-composer-confirm-modal` persisting `note_composer_confirm_merge: false` + Escape cancellation |
| **Replacement modes** | Link to new file / Embed new file / None | `note_composer_replacement`: `"link"` / `"embed"` / `"none"` (respects `use_wikilinks`) |
| **Config import** | `.obsidian/note-composer.json` | Imported automatically on Obsidian vault import (`obsidian_import.rs`) |

### Companion Core Plugins

| Plugin | Obsidian Behavior | Jasper Implementation |
| --- | --- | --- |
| **Unique Note Creator** | `YYYYMMDDHHmm`, `zk-prefixer.json` (`folder`, `template`, `format`), collision stepping across `m/h/d/w/M/y`, *Add unique internal link* | Full parity in [unique_note.js](../src/js/ui/unique_note.js) + `obsidian_import.rs` mapping (`unique_note_folder`, `unique_note_template`, `unique_note_format`) |
| **Random Note** | Ribbon die icon + command, skips current note when `>= 2` `.md` notes exist | Full parity in [random_note.js](../src/js/ui/random_note.js) (`#ribbon-random-note-btn`, `random-note-open`) |
| **Web Viewer** | Electron `<webview>` tabs, Reader Mode, Save to Markdown, History panel, `webviewer.json` (`openExternalURLs`, `markdownPath`) | Tauri child webviews (`wv-*`) with zero-IPC capability isolation, `ureq` + `ammonia` Reader Mode, `JasperTurndown` Save to Vault, 1,000-item `webviewer-history` sidebar, `webviewer.json` import |

---

## File Map

### Rust Backend

| File | Responsibility |
| --- | --- |
| [src-tauri/src/note_merge.rs](../src-tauri/src/note_merge.rs) | `merge_single_text`, `merge_single_note_at`, `apply_composer_template_file`, `join_bodies_auto`, and multi-select `merge_notes_at` + unit tests |
| [src-tauri/src/note_extract.rs](../src-tauri/src/note_extract.rs) | `ExtractRequest`, `ExtractReport`, `utf16_to_byte_offset`, `extract_section_at` (subpath link rewriting across slice/source/vault) + unit tests |
| [src-tauri/src/commands/merge.rs](../src-tauri/src/commands/merge.rs) | Tauri commands `merge_notes` (single & multi-note) and `extract_note_section` with File Recovery pre-images & cache updates |
| [src-tauri/src/commands/templates/engine.rs](../src-tauri/src/commands/templates/engine.rs) | `substitute_composer_template` + unit tests |
| [src-tauri/src/metadata/rewriter.rs](../src-tauri/src/metadata/rewriter.rs) & [mod.rs](../src-tauri/src/metadata/mod.rs) | Generic `rewrite_links_matcher` supporting `(bare, subpath)` vault-wide link retargeting |
| [src-tauri/src/vault_config.rs](../src-tauri/src/vault_config.rs) | Defaults, range/path validation, and unit tests for the 8 core plugin vault config keys |
| [src-tauri/src/obsidian_import.rs](../src-tauri/src/obsidian_import.rs) | Imports `note-composer.json`, `zk-prefixer.json`, `webviewer.json` and maps Obsidian plugin/command IDs |
| [src-tauri/src/webviewer.rs](../src-tauri/src/webviewer.rs) | `validate_label`, `validate_web_url`, `fetch_reader_page` (`ureq`), `extract_and_sanitize` (`ammonia`) + unit tests |
| [src-tauri/src/commands/webviewer.rs](../src-tauri/src/commands/webviewer.rs) | 10 `async fn` Tauri commands (`webviewer_ensure`, `webviewer_navigate`, `webviewer_set_bounds`, `webviewer_set_visible`, `webviewer_close`, `webviewer_nav_action`, `webviewer_set_zoom`, `webviewer_clear_data`, `webviewer_open_external`, `webviewer_fetch_reader`) + `close_all_for_window` / `close_all_webviews` |
| [src-tauri/src/nav_policy.rs](../src-tauri/src/nav_policy.rs) | `classify_for_webview` child-webview sandbox policy & `webviewer://navigated` event emission |
| [src-tauri/capabilities/default.json](../src-tauri/capabilities/default.json) | Scopes capabilities to `["main", "floating-*"]` so `wv-*` child webviews hold zero Tauri IPC permissions |
| [src-tauri/src/lifecycle.rs](../src-tauri/src/lifecycle.rs), [lib.rs](../src-tauri/src/lib.rs), [commands/mod.rs](../src-tauri/src/commands/mod.rs), [commands/registry/helpers.rs](../src-tauri/src/commands/registry/helpers.rs), [Cargo.toml](../src-tauri/Cargo.toml) | Module wiring, command registration, window/vault close cleanup, and `tauri` `unstable` feature (`Window::add_child`) |

### Frontend (`src/`)

| File | Responsibility |
| --- | --- |
| [src/js/ui/note_composer.js](../src/js/ui/note_composer.js) | Single-file merge (`startMergeCurrentFile`), `startExtractSelection`, `startExtractHeading`, `findHeadingSectionRange`, `#note-composer-confirm-modal`, `cancelNoteComposerConfirm`, `_refreshOpenTabsForPath`, and editor context menu |
| [src/js/ui/modals_switcher.js](../src/js/ui/modals_switcher.js) | `openQuickSwitcher` picker enhancements (`allowCreate`, `initialValue`, `instructions`, `Shift+Enter`/`Mod+Enter`, ARIA `listbox`/`option`) and gated `corePluginCmds` in Command Palette |
| [src/js/ui/unique_note.js](../src/js/ui/unique_note.js) | `createUniqueNote`, `generateUniqueNoteName`, `insertUniqueInternalLink` |
| [src/js/ui/random_note.js](../src/js/ui/random_note.js) | `pickRandomNote`, `openRandomNote` |
| [src/js/ui/webviewer.js](../src/js/ui/webviewer.js) & [src/js/ui/webviewer_history.js](../src/js/ui/webviewer_history.js) | `view-webviewer` registration, bounds `ResizeObserver`, overlay occlusion guard, Reader Mode & Save to Vault, `webviewer-history` sidebar view, Reading View HTTP link interception |
| [src/js/settings_panels/core_plugin_options.js](../src/js/settings_panels/core_plugin_options.js), [core_plugins.js](../src/js/settings_panels/core_plugins.js), [settings_ui.js](../src/js/settings_panels/settings_ui.js), [settings_ui_plugins.js](../src/js/settings_panels/settings_ui_plugins.js) | Gear options buttons, `core-plugin:<id>` sub-panels, live `syncCorePluginUi()` ribbon/command gating, `getWebViewerLocalOptions` / `openWebViewerClearDataModal` |
| [src/js/api/api_io.js](../src/js/api/api_io.js) & [src/js/api/api_webviewer.js](../src/js/api/api_webviewer.js) | Tauri `invoke` wrappers (`mergeNotes`, `extractNoteSection`, `webviewer*`) |
| [src/js/ui/actions.js](../src/js/ui/actions.js), [actions_extra.js](../src/js/ui/actions_extra.js), [file_tree.js](../src/js/ui/file_tree.js), [events.js](../src/js/core/events.js), [editor_ui.js](../src/js/editor/editor_ui.js), [listeners.js](../src/js/core/listeners.js), [views.js](../src/js/workspace/views.js), [workspace.js](../src/js/workspace/workspace.js) | Action routing, single-file tree menu item, `_modClick` modifier forwarding, Escape modal closing, Live Preview & Reading View link routing, `webviewer` tab `url`/`webMode` serialization & leaf disposal |
| [src/index.html](../src/index.html), [src/styles/webviewer.css](../src/styles/webviewer.css), [src/styles/components.css](../src/styles/components.css) | Ribbon buttons, `view-webviewer` pane DOM, `.qs-instructions`, `.confirm-dialog-check`, `.settings-subpanel-header`, script load order |
| [src/js/translations/en.js](../src/js/translations/en.js) (+ all 15 sibling locale files) | All 92 new UI strings across all 16 supported locales (`en`, `es`, `zh`, `fr`, `de`, `ja`, `ko`, `pt`, `ru`, `it`, `tr`, `pl`, `hi`, `id`, `vi`, `nl`) |

### Tests

| File | Coverage |
| --- | --- |
| [src/tests/core-plugins-pack-headless.html](../src/tests/core-plugins-pack-headless.html) & [.spec.js](../src/tests/core-plugins-pack-headless.spec.js) | Headless Playwright unit & integration checks for Note Composer (`findHeadingSectionRange`, single-mode merge, cancel/confirm, open-tab refresh, UTF-16 extract selection/heading, ARIA), Unique Note Creator, Random Note, Web Viewer & History, and Core Plugin Options |
| [src/tests/workspace-headless.html](../src/tests/workspace-headless.html) | `webviewer` tab `url` and `webMode` serialize/deserialize round-trip check |
| [src-tauri/tests/note_merge_integration.rs](../src-tauri/tests/note_merge_integration.rs) & inline `#[cfg(test)]` suites | Unit/integration tests across `note_merge.rs`, `note_extract.rs`, `engine.rs`, `vault_config.rs`, `obsidian_import.rs`, `webviewer.rs`, and `nav_policy.rs` |

---

## IPC Contract & Vault Configuration

### Note Composer IPC Commands

- **`merge_notes`** ([src-tauri/src/commands/merge.rs](../src-tauri/src/commands/merge.rs)):
  ```ts
  merge_notes(
    sources: string[],
    target: string,
    create_target: boolean,
    delete_mode: "trash" | "system" | "permanent",
    single_mode?: boolean,
    prepend?: boolean,
    template?: string,
    local_now?: [number, number, number, number, number, number]
  ) -> MergeReport
  ```
- **`extract_note_section`** ([src-tauri/src/commands/merge.rs](../src-tauri/src/commands/merge.rs)):
  ```ts
  extract_note_section(
    source: string,
    target: string,
    create_target: boolean,
    start_utf16: number,
    end_utf16: number,
    prepend: boolean,
    replacement_mode?: "link" | "embed" | "none",
    template?: string,
    local_now?: [number, number, number, number, number, number]
  ) -> ExtractReport // includes replacement & new_source_content
  ```

### Web Viewer IPC Commands

All 10 commands in [src-tauri/src/commands/webviewer.rs](../src-tauri/src/commands/webviewer.rs) are `async fn` and validate labels (`wv-...`) / URLs (`http`, `https`, or `about:blank`, rejecting internal hosts and BiDi obfuscation):
- `webviewer_ensure(label, url, x, y, width, height)`
- `webviewer_navigate(label, url)`
- `webviewer_set_bounds(label, x, y, width, height)`
- `webviewer_set_visible(label, visible)`
- `webviewer_close(label)`
- `webviewer_nav_action(label, "back" | "forward" | "reload")`
- `webviewer_set_zoom(label, zoom)` (clamped `0.5..=3.0`)
- `webviewer_clear_data()`
- `webviewer_open_external(url)` (`http`/`https` only)
- `webviewer_fetch_reader(url) -> ReaderPage { url, title, html }`

### Vault Config Keys (`.jasper/app.json`)

| Key | Default | Validation ([vault_config.rs](../src-tauri/src/vault_config.rs)) | Obsidian Source |
| --- | --- | --- | --- |
| `note_composer_replacement` | `"link"` | One of `"link"`, `"embed"`, `"none"` | `note-composer.json` -> `replacementText` |
| `note_composer_template` | `""` | Empty or safe vault-relative template path | `note-composer.json` -> `template` |
| `note_composer_confirm_merge` | `true` | Boolean | `note-composer.json` -> `askBeforeMerging` |
| `unique_note_folder` | `""` | Empty or `is_safe_subfolder` | `zk-prefixer.json` -> `folder` |
| `unique_note_template` | `""` | Empty or safe vault-relative template path | `zk-prefixer.json` -> `template` |
| `unique_note_format` | `"YYYYMMDDHHmm"` | Non-empty, `<= 64` chars, no control chars / `/` / `\` | `zk-prefixer.json` -> `format` |
| `webviewer_open_external_urls` | `true` | Boolean | `webviewer.json` -> `openExternalURLs` |
| `webviewer_markdown_folder` | `""` | Empty or `is_safe_subfolder` | `webviewer.json` -> `markdownPath` |

*(Per-device Web Viewer options `homepage`, `searchEngine`, and `customSearchEngine` live in `localStorage` under `jasper.webviewer.options` via [core_plugin_options.js](../src/js/settings_panels/core_plugin_options.js); history up to 1,000 items lives under `jasper.webviewer.history` via [webviewer_history.js](../src/js/ui/webviewer_history.js)).*

---

## Developer Guide

### Non-Negotiable Invariants
1. **UTF-16 offsets for CodeMirror 6 extractions**: `extract_section_at` expects UTF-16 code units from CM6 (`view.state.selection.main`) and converts them via `utf16_to_byte_offset`. Never slice Rust `&str` directly with CM6 positions.
2. **Keep CM6 dirty state clean after extraction or open-tab refresh**: Calling `handle.setDoc(...)` triggers CM6 change listeners (`onEditorDocChange`). Both `_runExtractPicker` and `_refreshOpenTabsForPath` must clear `editorSaveTimers.get(leafId)` and reset `tab.dirty = false`.
3. **Flush active edits and snapshot before mutations**: Run merges through `_mergeWithOpenTabs`, which saves every dirty note and canvas tab, stops if a note involved stays unsaved, holds saves while the merge runs, and refreshes open tabs afterwards. `_runExtractPicker` does the same with `_saveAllTextTabs` and `_refreshCleanTextTabs`. On the Rust side, take File Recovery snapshots (`snapshot_hook`) in `merge.rs`, and call `record_write` **before** `run_mutation` to suppress duplicate file-watcher echoes.
4. **Resolve modal promises on Escape**: `_confirmNoteComposerMerge` registers `cancelNoteComposerConfirm` so Escape in `events.js` resolves the pending Promise to `false` and restores previous focus cleanly.
5. **Preserve Tauri child-webview isolation**: `capabilities/default.json` must use explicit `"webviews": ["main", "floating-*"]` rather than `"windows": [...]`, and any Rust command mutating child webviews must stay `async fn` to avoid WebView2 deadlocks on Windows.
6. **Re-bind `ResizeObserver` after leaf DOM clones**: `renderWorkspaceTree()` reclones workspace leaf DOM nodes; `_mountWebViewerLeaf` tracks `st.vp` and recreates `st.ro` whenever `[data-role="wv-viewport"]` changes.
7. **Compare notes with `fsio::is_same_file`, never `==`**: `Note.md`, `./Note.md` and (on a case-insensitive disk) `note.md` are one file. Merging a note into itself would delete the only copy, so merge and extract refuse it.
8. **CM6 counts a line break as one unit**: `utf16_to_byte_offset` skips the `\r` of a CRLF on disk, or a selection in a CRLF note cuts the wrong text.
9. **Keep all 16 translation files in parity**: Every UI string added or changed in `src/js/translations/en.js` must be added to all 16 files under `src/js/translations/`.

### Verification Commands

```bash
# Rust formatting, lints, and tests (from repo root)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p jasper -p jasper-core --all-targets

# Playwright headless tests (includes core-plugins-pack-headless.spec.js)
npm run test
```
