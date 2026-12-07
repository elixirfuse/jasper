# jasper-import

Import engine for [jasper](https://github.com/whit3rabbit/jasper): converts
notes from third-party export formats into plain markdown notes (with YAML
frontmatter) inside a jasper vault.

The crate is a **portable core**: no UI, no async runtime, no HTTP stack of
its own. The same core serves the jasper desktop app (Rust path dependency),
and mobile hosts via the sibling `jasper-import-ffi` C-ABI crate.

## Supported formats

| Format | Input | Notes |
|---|---|---|
| Airtable | API | network; host supplies `HttpTransport` |
| Apple Journal | export `.html` pages | |
| Apple Notes | local Notes `.sqlite` | `sqlite` feature |
| Bear | `bear2bk` backup / iOS `ApplicationData` | SQLite + zip; reads the `-wal` file too |
| CSV | `.csv` | one note per row; writes a `.base` table view |
| Evernote | `.enex` | |
| Google Keep | takeout `.zip` / loose `.json` | |
| HTML | files / `.zip` / folder tree | |
| Logseq | graph folder | |
| Markdown folder | folder tree | |
| Notion | HTML/zip export | |
| Notion API | API | network |
| OneNote | local `.onepkg2`/`.one` exports | |
| OneNote | Microsoft Graph API | network |
| Roam Research | JSON export | |
| Samsung Notes | `.sdocx` / backup `.zip` | |
| TextBundle | `.textbundle` / `.textpack` / zip | |
| Tomboy Notes | `.note` XML | |

Network formats never open sockets themselves: hosts implement
[`HttpTransport`](src/http.rs) (desktop: any blocking client; mobile: the
native stack bridged over FFI). Tests run against a canned
[`MockTransport`](src/http.rs).

## Usage from Rust

```rust
use jasper_import::{
    detect_format, importer_for, FsVaultWriter, ImportContext, ImportOptions,
    SourceRoot,
};

let source = SourceRoot::from_disk_paths(&["/exports/My Takeout"])?;
let format = detect_format(&source); // best-effort, or ask the user

let ctx = ImportContext::new();
let vault = FsVaultWriter::new("/vaults/notes");
let opts = ImportOptions {
    output_folder: "Imported".into(),
    ..Default::default()
};

if let Some(format) = format {
    importer_for(format).import(&ctx, &source, &opts, &vault)?;
}
println!("{:?}", ctx.stats());
```

Progress and cancellation flow through `ImportContext`: poll
`ctx.should_stop()` semantics are handled by the importers between items;
call `ctx.cancel()` to stop a run, and implement `ImportHooks` to receive
status/progress/log events.

### Features

- `full` (default) = `zip` + `csv` + `sqlite`
- Each feature gates only the formats that need it; format modules compile
  out cleanly (`cargo check --no-default-features`).

## Usage from Swift / Android

`crates/jasper-import-ffi` exposes a small C ABI (header:
`include/jasper_import.h`):

```c
const char *fmts = jasper_import_formats();          // JSON array
const char *run  = jasper_import_run(config_json);   // blocking
jasper_import_string_free((char *) fmts);
jasper_import_string_free((char *) run);
```

`run`/`run_async` take a JSON config:

```json
{
  "format": "csv",
  "sourcePaths": ["/exports/rows.csv"],
  "vaultPath": "/vaults/notes",
  "options": { "outputFolder": "CSV import", "duplicates": "create-copy" }
}
```

and return `{"ok": bool, "error": ..., "durationMs": n, "stats": {...}}`.
`jasper_import_run_async` runs on a worker thread with an optional progress
callback `(kind, a, b, message, user_data)` (0 = status, 1 = progress,
2 = log-entry JSON) and supports `jasper_import_cancel` /
`jasper_import_wait` / `jasper_import_job_is_finished`.

Build artifacts: `cargo build -p jasper-import-ffi` produces
`libjasper_import_ffi.dylib` (iOS/macOS linking via the `.a` staticlib and
Android via the cdylib), plus the `rlib` for Rust hosts.

## Source layout

```
src/
  model.rs            source tree (picked files/folders), lazy loaders
  vault.rs            VaultWriter trait + fs/memory impls, path safety
  context.rs          progress/cancel/log with host hooks
  options.rs          ImportOptions (duplicates, templates, per-format opts)
  formats/base.rs     shared note-writing machinery (all importers)
  formats/*.rs        one module per format (+ tests, fixtures under tests/)
  html_to_md.rs       HTML -> Markdown (Turndown-parity over html5ever)
  markdown_output.rs  frontmatter merge, standardize, wikilink remap
  template.rs         {{variable}} note-template engine
  yaml.rs             bounded YAML subset for frontmatter
  time.rs             ISO-8601 / epoch / Core Data time helpers
  encoding.rs         BOM/charset-sniffing text decode
  zipio.rs            zip containers -> source trees (feature `zip`)
  protobuf_lite.rs    bounded protobuf wire decoder (Apple Notes)
  http.rs             HttpTransport trait for network importers
  source_ids.rs       source-id frontmatter stamp + vault index (Update)
  scan.rs             memoized forward search for the markup scanners
  util.rs, mime.rs    file-name sanitizing, MIME/extension helpers
  error.rs            ImportError / Result
```

Every importer honors: duplicate handling (`create-copy`/`skip`/`update`),
path sanitization with Windows-reserved-name/length budgets, birth/mtime
restoration where the source provides times, per-item failure reporting
(one broken note never aborts a run), and cancellation between items.

## Re-importing (`update` / `skip`)

Re-running an import into the same vault follows the reference importer:

- **Notes.** An earlier import is found by source id first, then by path.
  Importers whose source has a stable id stamp it into frontmatter:
  `bear-id`, `tomboy-id`, `onenote-id`, `logseq-source`, `roam-uid`,
  `notion-id`, `apple-notes-id`, `airtable-id`, and `html-source` (HTML
  stamps only when its `saveSourceId` option is on). A note renamed in the
  source is then updated in place. CSV, Keep, Markdown folder, TextBundle,
  Samsung Notes, ENEX and Apple Journal have no stable id and match by path
  only.
- **Edited notes are kept.** `update` skips a note whose vault copy was
  modified at or after the source's mtime.
- **A different note at the path is never overwritten.** If the note at
  the expected path records another source id, the import gets a sibling
  (`Note 1.md`). If two vault notes record the same id, neither is matched
  by id and matching falls back to the path.
- **Attachments.** An occupied name is judged before it is used: identical
  bytes are shared; a file from an earlier import (same creation time) is
  reused, or rewritten in place under `update` when the source is newer;
  anything else is passed over. Linux cannot set creation time, so there a
  changed attachment still lands as a new sibling.
- **Path claims are case-insensitive**, so `Foo.md` and `foo.md` never
  overwrite each other on macOS or Windows.
- **Known limit.** After a rename, the matched note keeps its old file name,
  so links written by title in Roam, Notion zip, Bear, Tomboy and OneNote
  Graph can dangle. The reference importer has the same limit.

## Untrusted-input limits

Every export is treated as hostile. The main caps (see the `MAX_*` consts):

| Limit | Value | Where |
|---|---|---|
| Source file read into memory | 4 GiB | `model.rs` `MAX_SOURCE_FILE_BYTES` |
| Zip entry, decompressed | 1 GiB | `zipio.rs` `MAX_ENTRY_BYTES` |
| Zip entry path depth | 128 | `zipio.rs` `MAX_ENTRY_DEPTH` |
| Bear backup entry | 512 MiB | `bear/mod.rs` `MAX_BEAR_ENTRY_BYTES` |
| HTTP response body | 1 GiB | `http.rs` `MAX_RESPONSE_BYTES` |
| HTML/DOM nesting | 256 | `html_to_md.rs` `MAX_DEPTH` |
| YAML frontmatter | 1 MiB, depth 32 | `yaml.rs` |
| Source id | 256 bytes | `source_ids.rs` `MAX_SOURCE_ID_BYTES` |
| Vault note read by the id index | 10 MiB | `source_ids.rs` `MAX_TEXT_FILE_SIZE` |

Zips picked from disk are opened as a stream through the file handle, not
read whole, so an export larger than 4 GiB still imports. Zips nested
inside another zip are read in memory, under the entry cap. Special files
(FIFOs, devices, directories named like files) are refused on the opened
handle without blocking.

## Testing

```bash
cargo test -p jasper-import -p jasper-import-ffi --all-targets
cargo clippy -p jasper-import --all-targets -- -D warnings
cargo clippy -p jasper-import --no-default-features --all-targets -- -D warnings
```

Fixtures under `tests/fixtures/` include recorded expected outputs; many
importer tests assert byte-for-byte conversions of the fixture inputs.
Hostile-input regressions live in `*hostile_tests.rs` files next to the
code they cover.

## License

MIT; see the repository license. Derived from the MIT-licensed reference
importer implementation.
