# jasper-import-ffi

C ABI bindings for the [jasper-import](../jasper-import) engine, for Swift
and Android (JNI) hosts. See the core crate's README for the format list,
Rust usage, and options; the header `include/jasper_import.h` is the
authoritative C surface and is hand-written (no bindgen step).

## Surface

| Function | Purpose |
|---|---|
| `jasper_import_version` | engine semver string |
| `jasper_import_formats` | JSON array of formats (id, label, extensions, defaultFolder) |
| `jasper_import_set_http_transport` | register/clear host HTTP callback for network importers |
| `jasper_import_detect` | best-effort format detection from picked paths |
| `jasper_import_run` | blocking run; returns run-result JSON |
| `jasper_import_run_async` | worker-thread run with progress callback |
| `jasper_import_cancel` | ask a job to stop at its next checkpoint |
| `jasper_import_wait` | join a job; returns run-result JSON |
| `jasper_import_job_is_finished` | non-blocking completion check |
| `jasper_import_job_free` | release a job handle |
| `jasper_import_string_free` | release any returned string |

## Supported formats

| Format | Input | Notes |
|---|---|---|
| Airtable | API | network; host supplies `HttpTransport` |
| Apple Journal | export `.html` pages | |
| Apple Notes | local Notes `.sqlite` | `sqlite` feature |
| Bear | `bear2bk` backup | SQLite + zip |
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

## Run config and results



`run`/`run_async` take a JSON config:

```json
{
  "format": "csv",
  "sourcePaths": ["/exports/rows.csv"],
  "vaultPath": "/vaults/notes",
  "options": { "outputFolder": "CSV import", "duplicates": "create-copy" }
}
```

and return `{"ok": bool, "error": ..., "durationMs": n, "stats": {...},
"log": [{"outcome", "name", "reason", "code"}, ...], "logTruncated": bool}`. A
long log drops its oldest messages before any failed or skipped item.
`jasper_import_run_async` runs on a worker thread with an optional progress
callback `(kind, a, b, message, user_data)` (0 = status, 1 = progress,
2 = log-entry JSON) and supports `jasper_import_cancel` /
`jasper_import_wait` / `jasper_import_job_is_finished`.

Build artifacts: `cargo build -p jasper-import-ffi` produces
`libjasper_import_ffi.dylib` (iOS/macOS linking via the `.a` staticlib and
Android via the cdylib), plus the `rlib` for Rust hosts.

## Core crate

See `../jasper-import/README.md` for the source layout, features, and
format table.

<!-- layout -->

## Testing

```bash
cargo test -p jasper-import-ffi      # C ABI surface tests
```

## License

MIT — see the repository license. Derived from the MIT-licensed reference
importer implementation.
