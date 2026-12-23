# Jasper Export (`jasper-export`)

Jasper ships a dedicated Rust export crate (`crates/jasper-export`) paired with per-window Tauri commands, a progress-streaming Transfer modal, and single-note PDF printing.

---

## Architecture & Supported Formats

All structured exports run inside `tokio::task::spawn_blocking` against an abstract `VaultReader` (`FsVaultReader` in the app; `MemoryVaultReader` in tests) and `ExportContext` (progress hooks, cancellation token, stats, and log entries):

### 1. Rust Export Formats (`crates/jasper-export/src/formats/`)

| Format ID (`ExportFormatId`) | Label | Destination | Notes |
|---|---|---|---|
| `markdown-folder` | Markdown folder | Folder | Notes + attachments; rewrites or keeps wikilinks, optionally strips frontmatter or flattens folders |
| `markdown-zip` | Markdown archive (.zip) | File (`.zip`) | ZIP archive of exported Markdown + attachments |
| `html` | HTML (single file) | File (`.html`) | Self-contained HTML export |
| `html-folder` | HTML site (folder) | Folder | Multi-file HTML output with linked assets |
| `textbundle` | TextBundle (`.textbundle`) | Folder/Bundle | TextBundle v2 package with `info.json`, `text.markdown`, and `assets/` |
| `textpack` | TextPack (`.textpack`) | File (`.textpack`) | Compressed TextBundle archive |
| `evernote-enex` | Evernote (`.enex`) | File (`.enex`) | Evernote XML export with embedded resources |
| `json` | JSON archive (`.json`) | File (`.json`) | Structured JSON dump of notes, metadata, and attachments |
| `csv` | CSV table (`.csv`) | File (`.csv`) | Tabular metadata & content export |
| `vault-zip` | Vault backup (`.zip`) | File (`.zip`) | Full vault ZIP archive |

### 2. Shared Export Options (`crates/jasper-export/src/options.rs`)
- **`scope` (`ExportScope`)**: `single-note`, `folder`, `notes` (explicit list), or `vault`.
- **`wikilink_mode` (`WikilinkMode`)**: `standard-markdown` (default — rewrites `[[Target|Alias]]` and `![[img.png]]` to relative Markdown links), `keep-wikilinks`, or `plain-text`.
- **`frontmatter_mode` (`FrontmatterMode`)**: `keep` (default) or `strip`.
- **`include_attachments`** (`bool`, default `true`), **`flatten_folders`** (`bool`), **`title_as_h1`** (`bool`), **`attachments_folder`** (`Option<String>`), and per-format **`format_options`**.

### 3. Files an Export Leaves Out
The transfer log names these files with the reason:
- **Failed**: folders that cannot be opened and names that are not portable (for example `a:b.md`), for `vault` and `folder` scopes (`FsVaultReader::unlisted`). Attachments the single-file HTML export cannot read are listed here too.
- **Skipped**: images over 25 MiB in a single-file HTML export (`MAX_INLINE_IMAGE_BYTES`), which are not embedded.

A long run returns at most 500 log entries: all failed and skipped ones first, then the newest others (`trim_log`).

Not in the log: images written in reference style (`![alt][id]`), which are not followed, and files other than images in a single-file HTML export, which appear there by name only.

### 4. Links
- `[[wikilinks]]` resolve as in the app (`jasper_core::link_resolver::LinkIndex`). Inline Markdown links and images (`![](path)`) resolve from the note's folder first, then like a wikilink. An image in either form is exported.
- `keep-wikilinks` leaves attachments at their vault path, so `[[name]]` and `[[folder/name]]` still find them.
- In HTML and Evernote exports a link to a note outside the export becomes plain text. Headings in HTML have ids; in a single file with several notes these start with `note-<n>-`.
- CSV cells that a spreadsheet would run as a formula get a leading `'`; the CSV importer takes it off again. `Title` is the frontmatter `title` when there is one, else the file name.

### 5. Single-Note PDF Export (`src/js/ui/export_pdf.js`)
- `exportNoteToPdf(relPath)` renders the note via `api.renderMarkdown(targetPath)`, sanitizes with `_sanitizeHtml`, rewrites `jasper-vault://` media URLs, runs post-processors (MathJax, Mermaid/Pele, syntax highlight), waits up to `1500 ms` for images to finish loading, mounts into `#jasper-print-root` (`body.jasper-printing`), and awaits `window.print()` (on macOS an IPC call that needs `core:webview:allow-print`; a refusal is reported in a toast). The print root is emptied on `afterprint` or by the next export, never on a timer: the print sheet does not block the page.

---

## Per-Session State & Security Boundaries

- **Per-window `ExportSlots` (`src-tauri/src/export_bridge.rs`)**: Each `VaultSession` owns `picked_export_dest`, `last_export_output`, and `active_export`. Closing or switching vaults calls `ExportSlots::reset()`, which cancels any running export and clears stored paths.
- **Native-picked destination & boundary validation**:
  - Destination paths come only from the native OS file/folder dialog in `transfer_pick_export_destination` or `transfer_save_text_export` (never from arbitrary JS paths).
  - A folder export never writes among existing files: when the picked folder is not empty, it goes into a new `<vault> export` folder inside it (`export_bridge::folder_export_target`). Exporting again makes `<vault> export 2`, it does not update the first one.
  - `validate_export_dest` rejects symlinks, paths equal to the vault root, and paths inside the active vault (preventing recursive self-export or vault corruption).
  - `transfer_run_export` re-validates that the picked destination matches the selected format's `DestinationKind` (`file` vs `folder`) and uses an `ActiveSlotGuard` so panics or early exits never leave `active_export` stuck.
  - `transfer_save_text_export` caps payloads at `MAX_TEXT_FILE_SIZE` (10 MB) and writes via `jasper_export::SingleFileSink::write`.

---

## Files & Module Map

| File | Role |
|---|---|
| [crates/jasper-export/src/lib.rs](../crates/jasper-export/src/lib.rs) | Pure-Rust (`#![forbid(unsafe_code)]`) export crate root |
| [crates/jasper-export/src/formats/mod.rs](../crates/jasper-export/src/formats/mod.rs) | `ExportFormatId`, `DestinationKind`, `FormatExporter` trait, and `exporter_for()` dispatch |
| [crates/jasper-export/src/options.rs](../crates/jasper-export/src/options.rs) | `ExportScope`, `WikilinkMode`, `FrontmatterMode`, `ExportOptions` |
| [crates/jasper-export/src/markdown.rs](../crates/jasper-export/src/markdown.rs) | Wikilink/embed rewriting & Markdown normalization |
| [crates/jasper-export/src/md_links.rs](../crates/jasper-export/src/md_links.rs) | Byte ranges of inline Markdown links and images |
| [crates/jasper-export/src/html_render.rs](../crates/jasper-export/src/html_render.rs) | Markdown to HTML and ENML, heading ids, URL scheme check |
| [crates/jasper-export/src/reader.rs](../crates/jasper-export/src/reader.rs) & [sink.rs](../crates/jasper-export/src/sink.rs) | `FsVaultReader`/`MemoryVaultReader` and `FsExportSink`/`SingleFileSink`/`MemoryExportSink` |
| [crates/jasper-export/tests/roundtrip.rs](../crates/jasper-export/tests/roundtrip.rs) | Crate-level format roundtrip tests |
| [src-tauri/src/export_bridge.rs](../src-tauri/src/export_bridge.rs) | `ExportSlots`, `validate_import_source`, `validate_export_dest` |
| [src-tauri/src/commands/export.rs](../src-tauri/src/commands/export.rs) | `transfer_list_export_formats`, `transfer_pick_export_destination`, `transfer_run_export`, `transfer_cancel_export`, `transfer_reveal_output`, `transfer_save_text_export` |
| [src/js/api/api_transfer.js](../src/js/api/api_transfer.js) | IPC wrappers + per-window `transfer://progress` listener |
| [src/js/ui/export_modal.js](../src/js/ui/export_modal.js) & [export_panel.js](../src/js/ui/export_panel.js) | Import/Export modal shell, progress bar, log drawer, and format/scope controls |
| [src/js/ui/export_pdf.js](../src/js/ui/export_pdf.js) | Single-note print/PDF export pipeline |
| [src/styles/import_export.css](../src/styles/import_export.css) | Transfer modal styles |
| [src/tests/export-headless.html](../src/tests/export-headless.html) & [.spec.js](../src/tests/export-headless.spec.js) | Playwright headless acceptance suite for export modal & PDF export |

---

## Testing

```bash
# Rust export crate & bridge tests
cargo test -p jasper-export
cargo test -p jasper export_bridge

# Playwright export suite
npx playwright test src/tests/export-headless.spec.js
```
