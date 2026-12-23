# Jasper Publish

How Jasper Publish generates, diffs, previews, and exports a self-contained static website from a vault, and how it compares to Obsidian Publish.

Unlike Obsidian Publish's hosted cloud service, Jasper Publish is a **local Static Site Generator (SSG) paired with an embedded loopback preview server (`127.0.0.1`)**. You pick an output folder on disk, review incremental file diffs, customize navigation and site options, preview the rendered website locally, and deploy the resulting static directory anywhere you choose.

## 1. Feature comparison: Obsidian Publish vs. Jasper Publish

| Feature | Obsidian Publish | Jasper Publish |
|---|---|---|
| Core plugin ID | `publish` | `publish` (`core_plugins.publish`) |
| Hosting model | Managed Obsidian cloud service (`publish.obsidian.md`) | Local static output folder + built-in `127.0.0.1` loopback preview server |
| Site profile config | Per-vault settings + remote site state | `<vault>/.jasper/publish.json` (vault-syncable) |
| Target destination | Hosted URL slug | Per-device `publish_targets[vaultId][siteId]` in global `jasper.json` |
| Max file size | 50 MB | 50 MB (`MAX_PUBLISH_FILE_SIZE`), notes 10 MB (`MAX_TEXT_FILE_SIZE`) |
| Special asset files | `publish.css`, `publish.js`, `favicon.ico`, `obsidian.css` | Same 4 filenames (`SPECIAL_PUBLISH_FILES`) |
| Inclusion precedence | `publish` frontmatter > excluded folders > included folders | Identical precedence |
| Review & diffing | New, Changed, Deleted / Unchanged-to-unpublish trees | `"new"`, `"changed"`, `"deleted"`, `"to-delete"` tri-state trees + text filter |
| Add linked notes | Bulk-select linked notes & embedded assets | BFS across `MetadataCache::links` for unexcluded notes and attachments |
| Compare & restore | Side-by-side text/image diff + "Use live version" | Line LCS text diff, side-by-side image diff, binary hash diff + snapshot restore |
| Reader features | Nav tree, search, graph, outline, backlinks, hover preview, theme toggle, sliding pages | Same interactive reader features, bundled into self-contained HTML/CSS/JS assets |
| CLI verbs | `publish:site`, `publish:status`, `publish:list`, `publish:add`, `publish:remove`, `publish:open` | Identical 6 verbs (`publish:*`) |

## 2. Enabling & entrypoints

Jasper Publish is gated behind the `publish` core plugin toggle in **Settings → Core plugins**. When disabled, Publish entrypoints remain hidden; enabling it (`syncPublishPluginUi()` in `src/js/ui/publish.js`) exposes:

- **Ribbon icon**: `#ribbon-publish-btn` (`data-action="publish-view-changes"`).
- **Command Palette** (`src/js/ui/modals_switcher.js`):
  - `publish-view-changes` — Publish: View changes
  - `publish-current-file` — Publish: Publish current file
  - `publish-open-live` — Publish: Open live site
- **Context menus**:
  - File tree note context menu (`src/js/ui/file_tree.js`): **Publish this file...**
  - Editor tab-pane more menu (`src/js/ui/actions.js`): **Publish this file...**

If no site has been created yet, opening Publish presents **Manage Sites** so you can create a site profile and select its output directory.

## 3. Configuration & storage

Configuration separates **vault-portable site settings** from **machine-local output paths** so syncing a vault across computers preserves your site setup without breaking local filesystem paths.

### Vault config: `<vault>/.jasper/publish.json`

Serialized as camelCase JSON (`src-tauri/src/publish/config.rs`):

```json
{
  "activeSiteId": "docs-site",
  "sites": [
    {
      "id": "docs-site",
      "slug": "docs-site",
      "name": "My Docs",
      "baseUrl": "https://notes.example.com",
      "options": { "...": "..." },
      "includedFolders": ["Public"],
      "excludedFolders": ["Private", "Public/Drafts"]
    }
  ]
}
```

#### `SiteOptions` keys

| Key (`camelCase`) | Default | Sanitization / Behavior |
|---|---|---|
| `siteName` | site `name` | Trimmed, capped at 120 chars; falls back to `site.name` if empty |
| `indexFile` | `""` | Vault-relative home note; normalized, rejects `..` and dotfiles |
| `logo` | `""` | Vault-relative asset path; normalized, rejects `..` and dotfiles |
| `noindex` | `false` | Emits `Disallow: /` in `robots.txt` when `true`, `Allow: /` when `false` |
| `defaultTheme` | `"system"` | One of `"light"`, `"dark"`, `"system"` |
| `showThemeToggle` | `true` | Renders light/dark switcher on generated pages |
| `showHoverPreview` | `true` | Enables floating internal-link preview popovers |
| `hideTitle` | `false` | Hides the `<h1>` page title banner |
| `readableLineLength` | `true` | Applies `.jp-readable` prose width constraints |
| `strictLineBreaks` | `false` | Passed through to `render_for_publish` |
| `slidingWindowMode` | `false` | Enables horizontal stacked-pane navigation mode (`data-stacked`) |
| `showNavigation` | `true` | Renders the left navigation sidebar |
| `navigationOrder` | `[]` | Custom ordered list of folders/files; normalized relative paths |
| `navigationHiddenItems` | `[]` | Paths hidden from the generated navigation tree |
| `showSearch` | `true` | Enables instant client-side search (`search-index.json`) |
| `showGraph` | `true` | Renders interactive local/global graph canvas (`site-data.json`) |
| `showOutline` | `true` | Renders heading Table of Contents sidebar |
| `showBacklinks` | `true` | Renders incoming link list at bottom of each note |

### Per-device output directory: `jasper.json`

Global app config stores `publish_targets: BTreeMap<vaultId, BTreeMap<siteId, String>>` (`src-tauri/src/config/types.rs`).

### Validation rules (`src-tauri/src/publish/config.rs`)

- **Site slug (`validate_slug`)**: Lowercase ASCII `a-z`, `0-9`, `-`; `1..=64` chars; cannot start or end with `-`.
- **Base URL (`validate_base_url`)**: Empty or `http://` / `https://` URL with a valid host (`https://` prepended if scheme omitted); rejects obfuscated URI chars via `jasper_core::nav_policy::contains_obfuscated_uri_chars`.
- **Folder filters (`normalize_folder_filter`)**: Normalizes `/` separators, trims empty segments, rejects `..`, dot-prefixed segments, NUL bytes, and empty paths.
- **Output directory (`validate_output_dir`)**: Must be an absolute path without `..`, created if absent, confirmed to be a directory, and **must not** be the filesystem root, the vault root itself, or inside `<vault>/.jasper`.

## 4. File eligibility, precedence & frontmatter

### Supported files (`src-tauri/src/publish/diff.rs`)

Any dot-prefixed file or folder segment (`.jasper/`, `.obsidian/`, `.trash/`, `.git/`) is excluded. Supported files under 50 MB (`MAX_PUBLISH_FILE_SIZE`):

- **Notes**: `*.md`, UTF-8, up to 10 MB (`MAX_TEXT_FILE_SIZE`). Publishing any other note is reported as failed, and a version already online stays.
- **Documents**: `*.pdf`
- **Images**: `png`, `jpg`, `jpeg`, `gif`, `webp`, `svg`, `bmp`, `avif`, `ico`
- **Audio**: `mp3`, `wav`, `ogg`, `m4a`, `flac`, `webm`
- **Video**: `mp4`, `webm`, `ogv`, `mov`, `mkv`
- **Special site files (`SPECIAL_PUBLISH_FILES`)**: `publish.css`, `publish.js`, `favicon.ico`, `obsidian.css`

### Selection precedence (`evaluate_publish_flag`)

For each supported file during `scan_changes`:

1. **Frontmatter `publish` key** (case-insensitive, markdown notes only):
   - `false` / `no` / `off` / `n` / `0` / `null` / `~` / empty → explicitly excluded (`Some(false)`)
   - `true` / `yes` (or any other non-empty value) → explicitly included (`Some(true)`)
   - A YAML comment after the value (`false # not ready`) is ignored
2. **`excludedFolders`**: folder match → excluded (`Some(false)`)
3. **`includedFolders`**: folder match → included (`Some(true)`)
4. **Otherwise**: neutral (`None`, unchecked unless already published)

### Frontmatter `permalink`

Notes with a YAML `permalink` field override their default output `.html` path during generation (leading/trailing slashes stripped, `.html` appended if absent, and invalid or traversal segments ignored). Republishing a note whose `permalink` changed deletes the page under the old name.

## 5. Review, diff, compare & restore workflow

1. **Manifest & Snapshots** (`src-tauri/src/publish/manifest.rs`):
   - `<output_dir>/.jasper-publish-manifest.json` records published entries (`path`, `outputRel`, `sha256`, `size`, `mtimeMs`, `isNote`, `permalink`).
   - `<output_dir>/.jasper-publish-sources/<path>` stores raw vault source snapshots for each published item so diffs and restores work offline without re-fetching.
   - A rebuild renders the notes you did not select from these snapshots, not from the vault, so unpublished edits never reach the site. Without a usable snapshot, the live note is used only if its SHA-256 still matches the manifest.
   - Only a missing manifest means "nothing published yet". One that exists but cannot be read or parsed stops the scan or publish with an error, because replacing it would forget every published page.
2. **Change Classification (`scan_changes`)**:
   - `"new"`: supported vault file not yet in the manifest (`checked: true` when `evaluate_publish_flag` resolves `Some(true)`).
   - `"changed"`: in manifest, vault SHA-256 differs from manifest SHA-256 (`checked: true` unless excluded by flag).
   - `"deleted"`: in manifest, no longer on disk in the vault (or excluded on disk) — offered for removal (`checked: true`).
   - `"to-delete"`: in manifest and unchanged on disk — listed separately (`checked: false`) so users can opt in to unpublishing live pages.
3. **Add Linked (`find_linked_files`)**:
   - Performs a BFS from selected notes across `MetadataCache::links` (resolving wikilinks and embedded attachments via `resolve_target`) and returns unexcluded dependencies to check in the Review tree.
4. **Compare & Restore (`compare_published_file`, `restore_file`)**:
   - **Text** (`md`, `css`, `js` up to 2 MB): line-level LCS diff (`"same"`, `"add"`, `"del"`).
   - **Images** (up to 10 MB): base64 data URLs (`localDataUrl` vs. `liveDataUrl`) + byte sizes.
   - **Binary fallback**: byte sizes and SHA-256 hashes.
   - **Use Published Version**: copies the `.jasper-publish-sources/` snapshot back into the vault atomically via `atomic_write_bytes` (with watcher echo suppression and metadata reindexing).
5. **Progress & Cancel** (`src/js/ui/publish_progress.js`):
   - `publish_apply_changes` accepts an `AtomicBool` cancel token (`publish_cancel`) and emits `publish://progress` events (`uploading`, `published`, `deleted`, `failed`, `cancelled`, `complete`) to the window that publishes only.
   - Every load, rebuild and save of an output folder (publish, saved site options, CLI add/remove) runs inside `PublishSlots::build`, one at a time. A second publish is refused while one runs; saving options waits for it.

## 6. Generated static site & preview server

### Output layout (`src-tauri/src/publish/generator.rs`)

```text
<output_dir>/
├── index.html                  # Designated indexFile, else a root index.md / Index.md, else an auto-generated index
├── <note>.html                 # Sanitized note pages (or custom permalink path)
├── <attachment>                # Copied PDFs, images, audio, video, special CSS/JS/favicon
├── assets/
│   ├── jasper-publish.css      # Built-in Publish site styles
│   ├── jasper-publish.js       # Client-side router, nav, search, graph, TOC, hover preview, theme
│   ├── site-data.json          # Navigation tree, per-page graph links, and backlinks
│   └── search-index.json       # Titles, paths, headings, and plain-text excerpts
├── robots.txt                  # Crawl directive controlled by SiteOptions.noindex
├── sitemap.xml                 # Page URLs; only with a base URL and without noindex, else removed
├── .jasper-publish-manifest.json
└── .jasper-publish-sources/    # Raw source snapshots (blocked by preview server)
```

Rendered HTML goes through `render_for_publish` (`src-tauri/src/parse/render.rs`), which generates slugged heading IDs for TOC anchors, resolves note/asset wikilinks and embeds into relative site links, extracts plain-text excerpts, and sanitizes HTML via `ammonia`. When `obsidian.css`, `publish.css`, `publish.js`, or `favicon.ico` are published, they are injected automatically into generated `<head>` / `<body>` templates.

- **Links**: `[[Note#Heading]]` and Markdown links to published notes (`[text](Note.md#Heading)`) lead to the page and the heading's id. An embedded note or PDF becomes a link. URLs in HTML and `sitemap.xml` are percent-encoded; `site-data.json`, `search-index.json` and `data-*` keys hold raw paths.
- **Comments**: text in `%%comments%%` is left out of the page, the search index, the graph and backlinks.
- **Uploading**: leave out `.jasper-publish-sources/` and `.jasper-publish-manifest.json`. The first holds the raw notes, with their frontmatter and `%%comments%%`. Only the local preview server blocks them; a web host serves them like any other file.

### Embedded preview server (`src-tauri/src/publish/preview.rs`)

- Binds `127.0.0.1:0` (OS-assigned ephemeral loopback port) on a Tokio task.
- Caps concurrent connections with a 16-permit `tokio::sync::Semaphore`.
- Serves static HTML, CSS, JS, JSON, SVG, media MIME types, directory `index.html`, and `<path>.html` fallback.
- Rejects `..` traversal, dot-prefixed segments, `.jasper-publish-*` internal metadata (`403 Forbidden`), and symlink escapes outside `output_dir`.
- Scoped to one window's vault: publish state lives on that window's `VaultSession` and resets with it when the vault closes or switches (`VaultSession::clear_identity` calls `publish.reset()`).

## 7. CLI reference

All 6 verbs operate against the active vault's selected site and its configured per-device `output_dir` (`src-tauri/src/cli/ops.rs`, `src-tauri/src/publish/cli.rs`):

| Command | Flags | Output / Behavior |
|---|---|---|
| `publish:site` | — | Tab-separated site summary (`slug`, `name`, `output`, optional `url`, active `preview` URL) |
| `publish:status` | `new`, `changed`, `deleted`, `total` | Lists `<status>\t<path>` diffs (excluding `to-delete` unless filtered), or total count |
| `publish:list` | `total` | Lists all published vault paths sorted from manifest, or total count |
| `publish:add` | `file=<name>` \| `path=<p>` \| `changed` | Publishes a single note/file or all `new` + `changed` files and rebuilds the site |
| `publish:remove` | `file=<name>` \| `path=<p>` | Unpublishes the file from manifest/output/snapshots and rebuilds the site; an error if it is not published (looked up in the manifest, so a note deleted from the vault works) |
| `publish:open` | `[file=<name> \| path=<p>]` | Starts preview server if stopped and opens site root or target page in the default browser |

## 8. Developer architecture & IPC map

- **Tauri IPC commands** (19 commands registered in `src-tauri/src/lifecycle.rs`, implemented in `src-tauri/src/commands/publish.rs`):
  - **Config & sites**: `publish_get_config`, `publish_pick_output_dir`, `publish_create_site`, `publish_update_site`, `publish_delete_site`, `publish_set_active_site`, `publish_set_filters`, `publish_save_options`
  - **Review, diff & build**: `publish_scan_changes`, `publish_find_linked`, `publish_apply_changes`, `publish_cancel`, `publish_compare_file`, `publish_restore_file`
  - **Preview & OS folder**: `publish_start_preview`, `publish_stop_preview`, `publish_preview_status`, `publish_open_preview`, `publish_open_output_folder`
- **Backend modules**: `src-tauri/src/publish/` (`mod.rs`, `config.rs`, `manifest.rs`, `diff.rs`, `generator.rs`, `site_assets.rs`, `preview.rs`, `cli.rs`)
- **Frontend modules**: `src/js/api/api_publish.js`, `src/js/ui/publish.js`, `src/js/ui/publish_review.js`, `src/js/ui/publish_settings.js`, `src/js/ui/publish_progress.js`, `src/styles/publish.css`
- **Localization**: All 121 `publish.*` keys live in `src/js/translations/*.js` across all 16 supported locales.
- **Tests**: `src-tauri/tests/publish_integration.rs`, Rust unit tests in `src-tauri/src/publish/*_tests.rs`, and Playwright tests in `src/tests/publish-headless.{html,spec.js}` and `src/tests/publish-site-script.spec.js` (runs the published site's script).
