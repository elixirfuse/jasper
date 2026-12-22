# Vault format & Obsidian compatibility

How a Jasper vault is laid out, how it compares to an Obsidian vault, and what
is (and is not) compatible.

> **Provenance.** Everything in the *Obsidian (confirmed)* columns was observed
> by **static analysis of the shipped Obsidian 1.15.1 macOS bundle**
> (`obsidian.asar` → `app.js` / `main.js`, plus `Info.plist`), using REA. Nothing
> was executed at runtime. Evidence IDs (REA session):
> `ev_6de55db4…861a` (obsidian.asar analysis), `ev_a5ba2a92…6143` (app.asar
> analysis), `ev_569749930…4708` / `ev_623ebee8…c899` (extractions). Items
> marked **(inferred)** are not directly confirmed. Re-verify against a newer
> Obsidian build before relying on a key/enum.

## 1. Layout at a glance

| | Obsidian | Jasper |
|---|---|---|
| Config dir | `.obsidian/` (default; per-vault configurable via `localStorage[<vaultId>-config]`, must start with `.`) | `.jasper/` (hardcoded `VAULT_CONFIG_DIR`) |
| Notes | `*.md`, resolved vault-wide | same |
| Other content | `.canvas`, `.base`, attachments, PDFs | same |
| Trash | `.trash/` (`trashOption: local`) | `.trash/` (`delete_mode: trash`) |
| Hidden files | any path segment starting `.` is ignored by the vault | same (dotfiles skipped in tree, search, link graph) |
| Registry | `obsidian.json` → `vaults[<16-hex>] = { path, ts, open? }` | `jasper.json` → `vaults[<16-hex>] = { path, ts, open }` |

Obsidian and Jasper config directories are **independent**; opening an Obsidian
vault in Jasper never reads or writes `.obsidian/` unless you run the explicit
import (§5), and even then it is read-only.

## 2. Per-vault config files

A config file that cannot be read or parsed never blocks a vault: Jasper uses
defaults. Before the next save replaces that file, it is renamed to
`<name>.unreadable-<suffix>.json` in the same folder, so its content can be
recovered by hand. The global `jasper.json` is handled the same way.

### `app.json` / `appearance.json`

Obsidian merges them as `Object.assign({}, appearance, app)` (app wins) and saves
by splitting on a fixed key set. Jasper uses the same merge/split mechanism with
different keys.

**Obsidian appearance-split keys (confirmed):** `accentColor`, `theme`,
`cssTheme`, `enabledCssSnippets`, `showViewHeader`, `showRibbon`, `nativeMenus`,
`translucency`, `textFontFamily`, `interfaceFontFamily`, `monospaceFontFamily`,
`baseFontSize`, `baseFontSizeAction`, `floatingNavigation`, `autoFullScreen`.
**Jasper appearance-split keys:** `accent_color`, `font_size`,
`reading_font_preset` (everything else goes to `app.json`).

Key mapping used by the importer (Obsidian → Jasper):

| Obsidian key (default) | Jasper key | Notes |
|---|---|---|
| `accentColor` (`""`) | `accent_color` | hex only; invalid → Jasper default |
| `baseFontSize` | `font_size` | 8–72 enforced |
| `textFontFamily` | `font_family` | allowlisted charset |
| `trashOption` (`system`) | `delete_mode` | `system→system`, `local→trash`, `none→permanent` |
| `attachmentFolderPath` (`/`) | `attachment_default_location` + `attachment_subfolder_path` | `/`→`vault`, `./`→`current`, `./x`→`current` *(lossy)*, `x`→`subfolder` |
| `useMarkdownLinks` (`false`) | `use_wikilinks` | **inverted** |
| `newLinkFormat` (`shortest`) | `new_link_format` | `shortest\|relative\|absolute` |
| `alwaysUpdateLinks` (`false`) | `auto_update_links` | |
| `defaultViewMode` (`source`) | `default_view_mode` | `source→editing`, `preview→reading` |
| `livePreview` (`true`) | `default_edit_mode` | `true→live_preview`, `false→source` |
| `propertiesInDocument` (`visible`) | `properties_display` | `visible\|hidden\|source` |
| `readableLineLength`, `strictLineBreaks`, `showInlineTitle`, `foldHeading`, `foldIndent`, `spellcheck`, `autoPairBrackets`, `showRibbon` | same, snake_case | |
| `showLineNumber`, `showIndentGuide`, `smartIndentList`, `autoConvertHtml`, `focusNewTab`, `promptDelete` | `show_line_numbers`, `show_indentation_guides`, `smart_indent_lists`, `paste_html_to_markdown`, `always_focus_new_tabs`, `confirm_delete` | |

**Not mapped (no Jasper equivalent / global in Jasper):** `theme`, `cssTheme`
(*per-vault in Obsidian, **global** in Jasper's `jasper.json`*),
`enabledCssSnippets`, `interfaceFontFamily`, `monospaceFontFamily`, `tabSize`,
`useTab`, `vimMode`, `userIgnoreFilters`, `pdfExportSettings`, mobile keys, etc.

### `workspace.json` — **incompatible**

| Obsidian (confirmed) | Jasper |
|---|---|
| `{ main, left, right, "left-ribbon", floating?, active, lastOpenFiles }`; nodes `type: split\|tabs\|leaf`; `workspace-mobile.json` on mobile | `{ root, activeLeafId, leftSidebar, rightSidebar, floatingWindows }`; nodes `kind: split\|leaf` |

Not imported. A mismatched/corrupt file falls back to a single empty pane.

### `hotkeys.json` — **different shape**

Obsidian: `{ "<pluginId>:<cmd>": [{ "modifiers": ["Mod","Shift"], "key": "F" }] }`
(confirmed). Jasper: `{ "<cmd>": ["mod+shift+f"] }`. The importer translates only
commands present in both: `switcher:open`, `command-palette:open`,
`global-search:open`, `markdown:toggle-preview`, `editor:toggle-bold`,
`editor:toggle-italics`. Others are listed under `skipped`.

### `core-plugins.json` — **different IDs**

Obsidian stores `{ id: bool }` (also reads a legacy array of enabled ids plus
`core-plugins-migration.json`). Its 30 ids (confirmed): `file-explorer`,
`global-search`, `switcher`, `graph`, `backlink`, `canvas`, `outgoing-link`,
`tag-pane`, `footnotes`, `properties`, `page-preview`, `daily-notes`,
`templates`, `note-composer`, `command-palette`, `slash-command`,
`editor-status`, `bookmarks`, `zk-prefixer`, `random-note`, `outline`,
`word-count`, `slides`, `audio-recorder`, `workspaces`, `file-recovery`,
`publish`, `sync`, `bases`, `webviewer`.

| Obsidian | Jasper | | Obsidian | Jasper |
|---|---|---|---|---|
| `file-explorer` | `files` | | `slash-command` | `slash-commands` |
| `global-search` | `search` | | `zk-prefixer` | `unique-note-creator` |
| `switcher` | `quick-switcher` | | `webviewer` | `web-viewer` |
| `backlink` | `backlinks` | | `footnotes` | `footnotes-view` |
| `outgoing-link` | `outgoing-links` | | `properties` | `properties-view` |
| `tag-pane` | `tags-view` | | `editor-status` | *(none)* |

All other ids are identical. Jasper also lists `format-converter`
(Jasper-only). Jasper core plugins are **bundled and not loaded from disk**.

### `types.json` — **compatible**

Both: `{ "types": { "<Property>": "<widget>" } }`, open-string widget values,
case-insensitive lookup in Obsidian (confirmed). Imported verbatim (existing
Jasper entries win).

### `community-plugins.json` and `plugins/<id>/`

Both: a JSON array of enabled ids plus
`<configDir>/plugins/<id>/{manifest.json, main.js, styles.css, data.json}`
(confirmed for Obsidian). Differences:

- **Trust model.** Obsidian gates community plugins behind a per-vault
  "Restricted mode" (`localStorage[enable-plugin-<appId>]`); on first open of a
  vault with plugins it also `globallyDisable()`s themes/snippets until the user
  decides. Jasper requires a **per-device** trust entry in `jasper.json`
  (`trusted_plugins[vaultId]`); the synced `community-plugins.json` alone never
  executes code (see §4).
- **Runtime.** Obsidian plugins run with Node/Electron access (`nodeIntegration:
  true`, `contextIsolation: false`). Jasper runs them in the Tauri webview with a
  partial `obsidian` API shim; Node `require()` and several `App` APIs are stubs.
  `main.js` is capped at 1 MB (many real plugins exceed this).
- Obsidian also blocks specific plugin versions and enforces `minAppVersion`
  (confirmed); Jasper does neither.

### Themes & snippets

Obsidian: `<configDir>/themes/<name>/{manifest.json, theme.css}` (legacy
`<name>.css`) and `<configDir>/snippets/*.css`. Jasper: folder themes only
(`manifest.name` must equal folder name, ≤1 MB CSS, no remote refs); **no
snippets loader**. Themes are never auto-imported.

## 3. Content formats

| Format | Obsidian (confirmed) | Jasper status |
|---|---|---|
| `.canvas` | JSON Canvas: `text`/`file`/`link`/`group` nodes, edges with side/end enums | **Compatible.** DOM+SVG renderer for `text`/`file`/`link`/`group` nodes and Bezier edges ([CANVAS.md](CANVAS.md)); unknown node types dropped; unknown extra fields round-trip on save. Rust indexes `file`, `group.background`, and `text` links/tags (`parse_canvas`) and updates them on rename (`rewrite_canvas_files`). |
| `.base` | YAML; `file.*` props: `file, name, basename, fullname, path, folder, ext, ctime, mtime, size, links, backlinks, embeds, tags`; `file.name` = short name (stem for `.md`) | **Partial.** Only `file.name/path/ext/folder`; block-YAML only (no flow `[..]`/`{..}` or `\|`/`>` scalars). |
| Path normalization | `normalizePath`: collapse `/`+`\`, strip edge slashes, NBSP/NNBSP→space, **NFC** | **Gap:** no NFC normalization (macOS NFD filenames vs NFC links). |
| Wikilink resolution | linkpath → closest/shortest, proximity to source | Exact path → basename → stem; ties by depth then lexicographic. No source-relative proximity. |
| Frontmatter | YAML properties | Hand-rolled subset parser (no flow style / multiline scalars). |

## 4. Security comparison

| Concern | Obsidian Desktop (confirmed) | Jasper |
|---|---|---|
| Renderer privilege | `nodeIntegration:true`, `contextIsolation:false`, `@electron/remote` | Tauri IPC only; no Node in webview |
| File serving | `app://<random36>/…` file protocol; `ACAO: *`; Range support | `jasper-vault://<token>/…`, constant-time token check, `ACAO: tauri://localhost`, `CSP: sandbox`, `nosniff`, `X-Frame-Options: DENY`, 100 MB cap, 16 MB range chunk |
| Path containment | `normalizePath` + `PS()` rejects `..` segments | `resolve_in_vault`: no abs/`..`, canonicalize + prefix check, Windows hazards (`CON`, `:`, trailing dot/space) |
| Symlinks | Followed, with realpath cycle detection | External symlinks **blocked** (stricter) |
| HTML sanitize | DOMPurify; `iframe` allowed with forced `sandbox`/`allow` allowlist hook; `style` forbidden | `ammonia` (Rust) + DOMPurify; no `iframe`; `data-*` allowlisted to four names; CSP without `'unsafe-inline'` for scripts (`'unsafe-eval'` only for the consent-gated plugin loader) — see [SECURITY.md](SECURITY.md) |
| External URLs | `javascript:/vbscript:/data:` blocked; confirm dialog for unknown schemes (remember via `openSchemes`); executable/UNC-share warnings before opening files | Same scheme policy (`classify`); `file:` hard-denied; loopback in-app **debug builds only** |
| Plugin gate | Restricted Mode toggle; first-open themes/snippets disabled | Per-device trust (`trusted_plugins`); **no on-disk plugin bypasses it** |
| Config files | read with no size cap (observed) | size-capped (1 MB), validated types/ranges, corrupt → defaults |
| Updates | signed asar (RSA-SHA256 + hash) | minisign-verified updater |
| Admin policy | managed-policy JSON (`plugins`, `themes`, `snippets`, `devTools`, `insider`, …), fail-closed | none |

### Fixed in this change

1. **Plugin consent bypass (critical).** `_selectEnabledPlugins` previously
   loaded any on-disk plugin whose id was `true` in `core-plugins.json` without a
   trust check; defaults even enabled ids like `graph`/`canvas`. A synced vault
   could plant `.jasper/plugins/graph/main.js` and run code with full IPC access.
   Now **every** on-disk plugin requires community-enabled **and** per-device
   trust. Covered by `plugin-consent-headless`.
2. Loopback (`localhost`, `127.0.0.1`, …) navigation is in-app **only in debug
   builds**; release sends it to the OS browser.
3. Untrusted per-vault JSON (`app/appearance/hotkeys/workspace/types`) is
   stat-capped (1 MB) before read.
4. `read_plugin_file` / `read_theme_css` now require the folder to be under
   `.jasper/plugins` / `.jasper/themes` (not merely inside the vault).
5. Theme remote-reference guard normalizes CSS comments and hex escapes before
   scanning (`@\69mport`, `url(/*x*/https:…)`). CSP remains the primary control.
6. `font_family` is validated in Rust like `accent_color`/`font_size`.

### Known remaining gaps

- No first-open "vault trust" prompt for a vault that ships plugins/themes
  (Obsidian's Restricted Mode UX).
- No executable-file confirmation if "open in default app" is ever added.
- Frontend still has no NFC path normalization (see §3).

The full list of accepted risks, including ones outside vault settings, is in
[SECURITY.md §9](SECURITY.md#9-accepted-risks-and-open-items).

## 5. Importing an Obsidian vault's settings

Opening the folder as a Jasper vault already works for notes, canvases, bases and
attachments. To also bring over settings, use the explicit commands (UI wiring is
a follow-up):

- `detect_obsidian_vault` — passive: is there a (contained) `.obsidian/`?
- `preview_obsidian_import` — returns the translated config, hotkeys, core
  plugins, types and a `skipped` list; changes nothing.
- `import_obsidian_config` — merges those into `.jasper/` and saves.

The UI is Settings > General > Import Obsidian settings, which previews and
asks before applying.

Guarantees (see `src-tauri/src/obsidian_import.rs`, unit-tested): `.obsidian/` is
only read; files are size-capped and symlink-contained; all mapped values go
through the same validation as native config; **community plugins, themes and
snippets are never imported or enabled** — they are listed in `skipped` so they
can be installed and trusted deliberately.

### Roadmap (not yet implemented)

1. Settings/starter UI: detect → preview → confirm import.
2. Optional configurable config-dir (`.obsidian` ↔ `.jasper`) — larger change;
   needs schema key-name translation layer, so import was chosen first.
3. NFC normalization in path/link resolution (needs `unicode-normalization`
   dependency — ask-first).
4. `.base` parity: more `file.*` fields, flow YAML.
5. `.obsidian/snippets` support; Restricted-Mode-style first-open prompt.

## 6. Unknowns

Static analysis only: Obsidian's runtime IPC behaviour, native addons
(`btime`, `get-fonts`), mobile and Sync-server enforcement were not observed;
the semantic graph for the largest minified bundles was partial (heap limits),
so conclusions above were corroborated by reading the extracted sources
directly.
