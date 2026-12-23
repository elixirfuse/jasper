# jasper-import: agent notes

Gotchas, lessons and decisions for this crate. The repo-root `AGENTS.md` /
`CLAUDE.md` rules still apply. User-facing behavior is in `README.md`.

## Verify

Run all of these before calling a change done. The no-default-features
build catches cfg-gated code (`zip`, `csv`, `sqlite`) that the default build
hides.

```bash
cargo fmt -p jasper-import -p jasper-import-ffi --check
cargo clippy -p jasper-import -p jasper-import-ffi --all-targets -- -D warnings
cargo clippy -p jasper-import --no-default-features --all-targets -- -D warnings
cargo test -p jasper-import -p jasper-import-ffi --all-targets
```

- Red-check every regression test: revert the fix, watch the test fail,
  restore it. Several "passing" tests here were found to pass vacuously.
- Files stay under ~400 lines. Put test modules in a sibling file with
  `#[cfg(test)] #[path = "x_tests.rs"] mod tests;`. Known exception:
  `formats/base.rs` (~815 lines; splitting the write paths out is pending).
- No `eprintln!`/`println!` in library code. Report through `ImportContext`
  (`report_failed`, `report_failed_err`); hosts read the log.

## Reference parity

The upstream obsidian-importer (MIT) is the behavioral reference. Check it
before changing re-import, naming or attachment behavior, and write down any
deliberate deviation here. Current deviations:

- **Duplicate source ids:** when two vault notes record the same id,
  neither matches by id and matching falls back to the path. Upstream takes
  the first one found; ours avoids picking a user's duplicate at random.
- **Notion HTML, code and math:** the passes that unescape brackets and
  escape `#` skip code and equations (`notion/passes.rs`); upstream runs them
  over the whole note and changes code samples.
- **Notion HTML, re-import (Update, Skip):** a page or attachment imported
  before keeps its vault path, and links in this run point there. Upstream
  plans new names around the files of the earlier import.
- **Notion API, dates with an offset** keep the clock time in the string
  (`date_to_note_string`). Converting needs the host's time zone, which a
  portable core does not know, and UTC could name another day.
- **Notion API, styled text:** the code marker is innermost and outer spaces
  stay outside the markers. The ported order printed the asterisks.
- **Notion API, formulas** convert completely or not at all
  (`notion_api/formula.rs`). A call left in Notion syntax makes the whole
  column an error, where the stored value was right.
- **Notion API, mentions** of a page that is not imported become its title
  and link. The port left the `[[NOTION_PAGE:id]]` marker in the note.
- **Airtable formulas:** a formula over the primary field, and a lookup or
  rollup of a primary or computed field, keep Airtable's static value: the
  notes have no such property, so upstream's column is blank. A formula over
  a converted field reads `formula["X"]`, not `note["X"]`.
- **Airtable partial failures:** an unreadable table or view is reported and
  the rest imports. `Update` then leaves earlier notes that link to it (and
  their `.base`) alone, so the gap does not replace good data.

## Untrusted input

Every export and every vault file is hostile (synced folders, shared
exports). Rules learned the hard way:

- **Recursive parsers need a depth cap AND a step/element budget.** Stack
  overflow is an uncatchable abort. Examples: `html_to_md.rs` `MAX_DEPTH`,
  `evernote_enex/xml.rs` (`MAX_DEPTH`, `MAX_EVENTS`, `MAX_ELEMENTS`),
  `protobuf_lite.rs` (`MAX_NESTING_DEPTH`, `MAX_STEPS`). Notion API depth is
  saved and reset per page, plus `MAX_TOTAL_BLOCK_DEPTH`, because a
  per-page counter alone leaked across pages.
- **Never trust a declared size.** Reserve at most a small prealloc
  (`zipio.rs` `MAX_PREALLOC`) and bound the read with `take(cap + 1)`, then
  check the length. A zip header claiming 4 GiB is free to write.
- **Stat before read** everywhere a file is slurped, including whole-vault
  passes (`source_ids.rs` skips files over `MAX_TEXT_FILE_SIZE` or of
  unknown size).
- **Special files:** `model.rs` opens with `O_NONBLOCK` and checks
  `is_file()` on the opened handle (fstat). Opening a FIFO without the flag
  blocks before any check runs; checking the path instead of the handle is
  a swap race.
- **ENEX streams per note** (`for_each_wanted`) with a per-note budget.
  `parse_wanted` (whole-file) is `cfg(test)` only; don't reintroduce it on
  the import path.

## Scanners: quadratic traps

The Logseq and Roam markup scanners walk a note and, at every opener
(`[[`, `((`, `{{embed`, `[x](`), search forward for the closer. With many
unclosed openers each search rescans to the end: `[[` x 20,000 took 0.3
to 2 s per pass.

- Use `scan::ForwardFind` (memoized "first occurrence at or after `from`")
  or `scan::SearchMemo` (caller-supplied search bounded by `to`) for any
  opener-then-closer search. The Logseq asset scanner also memoizes dead
  start positions.
- Logseq link bodies are capped (`links.rs` `MAX_LINK_INNER_BYTES` = 4 KiB)
  so worst-case work stays bounded even where memoization can't apply.
- Measure, don't assume: probe each opener at 5k and 20k repeats in a
  release build. A time ratio near 4 is linear; near 16 is quadratic.
  In-tree timing tests use generous bounds so debug builds don't flake.

## Text handling

- **Lowercase with `to_ascii_lowercase` when byte offsets must line up**
  with the original string. `str::to_lowercase` changes byte lengths
  (`İ` becomes 3 bytes), so offsets found in the lowered copy land off a
  char boundary and slicing panics. Unicode lowercase is fine for keys that
  are never used to slice.
- Slice only on char boundaries; prefer `str::get` over indexing on
  anything derived from input.

## Writing to the vault

- **Path claims are case-insensitive.** `base.rs` `claim_key` lowercases,
  and any importer keeping its own planned-path set (`html.rs`,
  Apple Notes) must lowercase too, or `Foo.md` and `foo.md` overwrite each
  other on macOS/Windows.
- **One bad item never aborts a run.** A failed attachment or note write is
  reported and the import continues (Samsung Notes, TextBundle, OneNote
  `.one` files all go through `write_attachment`).
- **Never overwrite what isn't ours.** `update` skips a note whose vault
  copy is at least as new as the source (`VaultWriter::modified_ms`). A
  note at the expected path that records a different source id gets a
  sibling instead.
- **Attachment identity is the creation time**, as upstream: an import
  stamps it and edits don't change it. `VaultWriter::created_ms`,
  `file_size` and `modified_ms` default to `None`; when either side is
  unknown, an occupied name is treated as someone else's file. Walk all
  candidate names (`img.png`, `img 1.png`, ...): stopping at the first free
  name added one more sibling on every re-import.
- **macOS creation time:** `vault.rs` `set_created_macos` passes only the
  timestamp to `setattrlist(2)`. A length header in the buffer stamped
  every file with a date around 2106. Only the test that writes to a real
  folder caught it; keep that test. Linux can't set creation time at all.
  The Windows branch compiles but has not run on Windows.

## Source ids (`update` after a rename)

- `ImporterBase::with_source_ids(property, save)` turns it on per importer;
  `NoteWrite.source_id` carries the id; `write_planned_note` does the
  Skip/Update/Create decision.
- Ids are validated by `source_ids::valid_source_id`: trimmed, 1 to 256
  bytes, no control characters, U+2028/U+2029 or BOM (a line break would
  end the frontmatter line and inject properties). Invalid ids are ignored,
  not errors.
- Ids are written through the crate's YAML emitter so `123` or `true`
  read back as strings.
- The vault index is built once per run, lazily, skipping dot-folders and
  non-`.md` files, capped at 200,000 files and depth 128.
- Formats with no stable id (CSV, Keep, Markdown folder, TextBundle,
  Samsung Notes, ENEX, Apple Journal) match by path only, as upstream.
- Known limit: the matched note keeps its old file name, so links written
  by title (Roam, Notion zip, Bear, Tomboy, OneNote Graph) can dangle after
  a rename. Upstream has the same limit.

## Archives

- **Picked zips:** use `ZipSource::from_source(file)`, never
  `ZipSource::open(file.read_bytes()?)`. On-disk files stream through the
  handle (`SourceFile::open_seekable`), so exports over the 4 GiB
  `MAX_SOURCE_FILE_BYTES` import. In-memory sources fall back to their
  bytes. Nested zips (Notion, Keep) are read in memory under the entry cap.
- Bear backups have their own reader (`BearZipArchive`, its own
  `from_source` and `MAX_BEAR_ENTRY_BYTES` cap) because they bypass
  `zipio`. Any new archive path needs its own decompression cap.
- Entry lookup goes through the normalized index, not `by_name`: Windows
  zips store `dir\\b.md` or `./a.md`.

## Format notes

- **Bear iOS (`ApplicationData`):** read with
  `read_bear_application_database_with_wal`; the `-wal` lookup ignores
  case. An unreadable `-wal` is reported and the main database still
  imports. Unverified: whether real exports ever include a `-wal`
  (`unzip -l` on one real export would settle it).
- **Apple Notes:** prefers `NoteStore.sqlite`; attachment suffixes match
  only on a `/` boundary.
- **HTML:** when the extracted main content has no text and no
  content element (img, table, pre, ...), the full page is converted
  instead (`html/convert.rs` `is_usable_extraction`, the reference's
  `usable` test).

## Tests

- The root `.gitignore` ignores `TODO.md` anywhere, which silently drops
  a fixture named after a Roam/Logseq `TODO` page
  (`tests/fixtures/roam/expected/help-graph-excerpt/TODO.md` is
  force-added). Run `git status --ignored crates/` before committing
  fixtures, and check the committed tree passes, not just the working tree.

- Temp directories need a unique name per call: pid plus an atomic
  counter, not just the clock. Parallel tests read the same nanosecond, and
  a FIFO test once returned early on "File exists" and passed without
  testing anything.
- Hostile-input regressions go in `*hostile_tests.rs` next to the code.
  Prefix adversarial repeats with something that can't form a valid token
  (`"[x] "`), or the "unclosed" input legitimately parses.
