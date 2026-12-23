# Periodic Notes (Daily, Weekly, Monthly, Quarterly)

Jasper supports four periodic note cadences — **daily**, **weekly**, **monthly**, and **quarterly** — across the Rust backend, per-vault config, template engine, settings UI, calendar sidebar view, command palette, CLI, deep links, and Obsidian vault importer.

---

## 1. Cadences & Core Plugins

| Cadence | `Period` variant | Default format | Example filename (`2026-12-09`) | Core plugin gate |
|---|---|---|---|---|
| Daily | `Period::Daily` | `YYYY-MM-DD` | `2026-12-09.md` | `daily-notes` (default `true`) |
| Weekly | `Period::Weekly` | `GGGG-[W]WW` | `2026-W50.md` | `periodic-notes` (default `true`) |
| Monthly | `Period::Monthly` | `YYYY-MM` | `2026-12.md` | `periodic-notes` (default `true`) |
| Quarterly | `Period::Quarterly` | `YYYY-[Q]Q` | `2026-Q4.md` | `periodic-notes` (default `true`) |

- Core plugin defaults are registered in `src-tauri/src/plugins/state.rs` (`CORE_PLUGIN_DEFAULTS`) and mirrored in `src/js/settings_panels/core_plugins.js` (`CORE_PLUGIN_ENTRIES` / `defaultsOn`).
- On the frontend, `isPeriodicEnabled(period)` (`src/js/ui/periodic_notes.js`) checks both the core plugin toggle (`daily-notes` for daily; `periodic-notes` for weekly, monthly, and quarterly) and the cadence-level `periodic_<period>_enabled` setting.

---

## 2. Configuration & Validation

Per-vault periodic note settings are stored as 16 flat `snake_case` keys in `<vault>/.jasper/app.json` (outside `APPEARANCE_KEYS`, routed through `vault_config::split_save`):

| Key pattern | Type | Default | Validation (`src-tauri/src/vault_config.rs`) |
|---|---|---|---|
| `periodic_<period>_enabled` | `bool` | `true` | Must be a JSON boolean |
| `periodic_<period>_format` | `string` | See §1 table | `periodic_notes::is_valid_periodic_format` |
| `periodic_<period>_folder` | `string` | `""` (vault root) | Empty or `is_safe_subfolder` (no leading `/`, `\`, `..`, empty segments; `<= 255` chars) |
| `periodic_<period>_template` | `string` | `""` (blank note) | `is_valid_note_template` (empty or safe vault-relative `.md` path, no `:`, no `.` / `..`) |

`<period>` is `daily`, `weekly`, `monthly`, or `quarterly`.

- **Defaults & sanitization**: `vault_config::inject_defaults` fills missing keys for every `Period::all()`, and `vault_config::validate_config` resets any malformed or hostile synced value back to its default before the config reaches the frontend or backend commands.
- **Format safety (`is_valid_periodic_format`)**: Rejects blank strings, lengths `> 64` chars, control characters, leading/trailing `/`, `\\`, `..`, `//`, and reserved filename characters (`: * ? " < > |`). Nested subfolders inside the format string (such as `YYYY/MM/YYYY-MM-DD`) are allowed and validated component-by-component via `jasper_core::security::validate_vault_rel_path`.
- **First day of week**: Global `first_day_of_week` in `jasper.json` (`"auto"`, `"sunday"`, `"monday"`, `"saturday"`) is resolved via `periodic_notes::first_day_from_str` on the backend (`"sunday"` → `0`, `"saturday"` → `6`, `"monday"`/`"auto"` → `1`) and `dtPrefs().firstDay` on the frontend (`src/js/ui/date_fmt.js`).

---

## 3. Date Math, Formatting & Round-Trip Parsing

### Backend (`src-tauri/src/periodic_notes/`)

- **`mod.rs`**:
  - `CivilDate` uses Howard Hinnant's proleptic Gregorian `days_from_civil` / `civil_from_days` algorithms (`parse_iso` rejects impossible calendar dates such as `2026-02-30`).
  - `iso_week_date()` computes exact ISO 8601 `(week_year, week)` where week 1 contains January 4 / the first Thursday (for example, `2020-12-31` and `2021-01-01` → `(2020, 53)`, `2024-12-30` → `(2025, 1)`).
  - `locale_week_date(first_day)` computes locale-aware `(week_year, week)` (delegating Monday-start to ISO 8601, and using week-1-contains-Jan-1 for Sunday/Saturday starts).
  - `quarter()`, `period_start(period, first_day)`, and `step(period, delta)` normalize monthly/quarterly steps to the first day of the month/quarter.
  - `list_existing_notes(root, cfg, period, first_day)` scans `cfg.folder` via `fsio::read_tree_under` (or `fsio::read_tree` when empty), filters matching `.md` files with `parse_periodic_date`, and sorts newest first.
  - `find_adjacent_existing(root, all_cfg, period_opt, current_rel, forward, first_day)` resolves the closest strictly earlier or later existing periodic note. When `period_opt` is `None` (`"auto"`), it checks enabled cadences in `Period::all()` order to identify the active note's period.
- **`format.rs`**:
  - `tokenize_format` parses `[literal]` bracket escapes and matches tokens longest-first on `Vec<char>` (never byte-indexing, so multi-byte UTF-8 formats like `YYYY年M月D日` never panic).
  - Supported tokens: `YYYY`, `YY`, `GGGG`, `GG`, `gggg`, `gg`, `MMMM`, `MMM`, `MM`, `M`, `DD`, `D`, `WW`, `W`, `ww`, `w`, `dddd`, `ddd`, `Q`, `HH`, `mm`, `ss`. Template text (`{{date:...}}`, `{{time:...}}`) also has `Do`, `hh`, `h`, `H`, `A` and `a`; file names do not, so a format like `Journal YYYY-MM-DD` keeps its letters.
  - `resolve_rel_path(cfg, period, date, first_day)` formats the stem (`period_stem`: a week has one name on all its days, taken from its first day when the format holds a month or a day), prefixes `cfg.folder`, appends `.md`, validates every path segment with `validate_vault_rel_path`, and returns `(rel_path, title)`.
  - `parse_periodic_date(rel_path, cfg, period, first_day)` strips `cfg.folder` and `.md`, runs recursive token matching (`match_parts` over `<= 64` format chars, at most `MAX_MATCH_STEPS` calls), reconstructs the `CivilDate`, and verifies an exact round-trip (`period_stem(candidate, ...) == stem`) so impossible dates (e.g. `2025-W53`) and non-periodic notes never match.

### Frontend (`src/js/ui/date_fmt.js`)

- `dtIsoWeek(date)` and `dtLocaleWeek(date, firstDay)` mirror Rust's week algorithms using `Date.UTC` day arithmetic to avoid local DST hour-shift drift.
- `dtQuarter(date)` returns `1..=4`.
- `dtFormat(date, fmt, locale, firstDayOpt)` extends `_DT_TOKEN_RE` with `GGGG`, `GG`, `gggg`, `gg`, `WW`, `W`, `ww`, `w`, and `Q` alongside existing date/time tokens and `[...]` literal escapes. It knows the template tokens too, so file names go through `formatPeriodicPreview` (`src/js/ui/periodic_notes.js`), which mirrors the file-name tokens and `period_stem`.

---

## 4. Creation, Templates & Navigation Lifecycle

### IPC Commands (`src-tauri/src/commands/periodic.rs`)

Registered in `src-tauri/src/lifecycle.rs`, exported from `src-tauri/src/commands/mod.rs`, and wrapped on `api` in `src/js/api/api_io.js`:

| Command | Arguments | Behavior |
|---|---|---|
| `resolve_periodic_note` | `period`, `date?` | Read-only resolution of `{ period, date, rel_path, title, exists }` |
| `open_or_create_periodic_note` | `period`, `date?`, `time?` | Opens existing file or creates parent dirs + note with template expansion; returns `{ period, date, rel_path, title, created, template_warning? }` |
| `navigate_periodic_note` | `period`, `current_rel`, `direction`, `existing_only` | Returns `Option<String>` rel-path for `"prev"` or `"next"` (`period: "auto"` auto-detects cadence) |
| `list_periodic_notes` | `period` | Returns `Vec<{ date, rel_path, title }>` sorted newest first |

### Open-or-Create Execution Flow

1. Frontend `openPeriodicNote(period, dateOrIso)` (`src/js/ui/periodic_notes.js`) checks `isPeriodicEnabled(period)` and passes the local calendar date (`YYYY-MM-DD`) and local time (`HH:mm:ss`) to `api.openOrCreatePeriodicNote`.
2. `open_or_create_periodic_note` resolves `(rel_path, title)` and checks `security::resolve_in_vault(&root, &rel_path)`:
   - If the target already exists as a file, it returns immediately with `created: false` (no write, no template expansion, no inline-title rename hijack).
3. When creating a new file:
   - Only `cfg.template` (`periodic_<period>_template`) is expanded—blank `new_note_template` is never applied.
   - `substitute_template_vars_for_date` (`src-tauri/src/commands/templates/engine.rs`) substitutes `{{title}}`, `{{date}}`/`{{date:fmt}}`, and `{{time}}`/`{{time:fmt}}` for the target period's date rather than always using "today".
   - If the configured template file cannot be read, creation still proceeds with empty content and returns `template_warning` so the frontend can surface a non-blocking toast.
   - Before submitting to the serialized mutation worker (`run_mutation`), `record_write` is called for every ancestor directory (`ancestor_folders(&rel_path)`) and `rel_path` itself for watcher-echo suppression.
   - Inside `run_mutation`, `ensure_ancestor_folders` creates missing parent directories step-by-step via `fsio::create_folder_at` (catching symlinks at each level), then `fsio::create_note_at` writes the note atomically.
   - `super::fs::reindex_after_write` updates the metadata cache immediately.
4. On the frontend, `created: true` refreshes the file tree (`reloadVaultTree()` for nested folders, or `VAULT.push` + `renderFileTree()` for root files), opens the file via `openFileInEditor(res.title, res.rel_path)`, shows a toast, and triggers `scheduleSidebarViewsRefresh()`.

---

## 5. UI Surfaces & Frontend Architecture

### Commands, Actions & Hotkeys

- **Commands (`src/js/core/data.js`, `src/js/ui/modals_switcher.js`)**: `open-daily-note`, `open-weekly-note`, `open-monthly-note`, `open-quarterly-note`, `open-prev-periodic-note`, and `open-next-periodic-note`.
- **Actions (`src/js/ui/actions.js`)**: `open-daily-note` delegates to `openPeriodicNote('daily')` when `periodic_notes.js` is loaded (preserving a legacy `Daily Note <date>.md` fallback for isolated headless fixtures that omit `periodic_notes.js`); the weekly, monthly, quarterly, prev, and next actions call `openPeriodicNote(...)` and `navigatePeriodicNote(...)`.
- **Hotkeys (`src-tauri/src/hotkeys/mod.rs`)**: All six commands are registered in `default_hotkeys()` with `vec![]` so users can bind custom chords in Settings -> Hotkeys.

### Settings Panel & Search

- **Panel (`src/js/settings_panels/periodic_notes.js`)**: Adds the `Periodic notes` tab (`data-tab="periodic-notes"` in `src/index.html`) with sections for Daily, Weekly, Monthly, and Quarterly notes: enable toggle, date format input with live preview (`_updatePeriodicFormatPreview`) and inline validation error, vault-relative folder input (rejecting `..`, leading `/`, and `\\`), and template dropdown (`_populatePeriodicTemplateSelects`).
- **Persistence & Search**:
  - `src/js/settings_panels/settings_ui.js` reflects all 16 `periodic_*` values in `_applySettingsToPanel()` and populates template selects on tab open.
  - `src/js/core/events_settings.js` updates live format previews on `input`, validates and persists changes on `change` via `_setVaultConfigKey`, and refreshes sidebar views when `periodic_*`, `locale`, or `first_day_of_week` changes.
  - `src/js/settings_panels/settings_search.js` includes `'periodic-notes'` in `_LIVE_SEARCH_PANELS` and matches each row's nearest preceding `.settings-group-heading` (`_rowGroupHeadingText`) so searching `"weekly"` or `"quarterly"` surfaces the matching cadence rows live.

### Calendar Sidebar View

- Registered with `registerSidebarView` in `src/js/ui/periodic_sidebar.js` (`id: 'periodic-notes'`, `pluginId: 'periodic-notes'`, `defaultSide: 'right'`, `followsFile: false`) and styled in `src/styles/periodic_notes.css`.
- Renders:
  1. **Quick-open grid**: Today, This week, This month, This quarter buttons showing live formatted names.
  2. **Quarter strip**: `Q1`–`Q4` buttons for the viewed year, highlighting the active quarter.
  3. **Month calendar**: Prev/Next/Today navigation, clickable month title (opens monthly note), clickable week-number column (`W<n>`, opens weekly note), and day cells (open daily note).
- **Sunday-start week alignment**: Each row's week button anchors on `rowStart + 3 days` (`weekAnchor`) rather than `rowStart` itself, so Sunday-start calendars map each Sun–Sat row to its true ISO week (Wednesday/Thursday) instead of the previous ISO week.
- **Existing-note indicators**: `_existingSet` formats dates returned by `api.listPeriodicNotes(period)` with `formatPeriodicPreview` so `.has-note` indicator dots match regardless of `first_day_of_week` or custom format strings.

### Localization

All 16 translation files under `src/js/translations/` (`en`, `es`, `zh`, `fr`, `de`, `ja`, `ko`, `pt`, `ru`, `it`, `tr`, `pl`, `hi`, `id`, `vi`, `nl`) define all 42 keys (`commands.open-*`, `settings.tab_periodic_notes`, `settings.core_plugins.plugin_*.periodic-notes`, `settings.periodic.*`, `panel.periodic_notes`, and `periodic.*`).

---

## 6. CLI, Deep Links & Obsidian Import

### CLI (`src-tauri/src/cli/`, `src-tauri/src/cli_server/ops_exec.rs`, `src/js/core/listeners.js`)

- **Allowlisted GUI commands** (`CLI_ALLOWED_COMMANDS` / `_CLI_ALLOWED_COMMANDS`): `open-daily-note`, `open-weekly-note`, `open-monthly-note`, `open-quarterly-note`, `open-prev-periodic-note`, `open-next-periodic-note`.
- **Vault verbs** (`cli/ops.rs` + `cli/ops_periodic.rs`):
  - `<daily|weekly|monthly|quarterly>:path [date=YYYY-MM-DD]` — prints resolved vault-relative path.
  - `<daily|weekly|monthly|quarterly>:read [date=YYYY-MM-DD]` — reads existing periodic note contents.
  - `<daily|weekly|monthly|quarterly>:append content=<t> [date=YYYY-MM-DD] [heading=<h>] [raw]` — creates the periodic note (with folders + template) if absent, then appends text.
  - `<daily|weekly|monthly|quarterly>:prepend content=<t> [date=YYYY-MM-DD] [heading=<h>] [raw]` — creates the periodic note if absent, then prepends text (after frontmatter).
  - Write ops record watcher-echo suppression via `periodic_op_paths`, run inside `run_mutation`, and reindex `res.written` in `cli_server/ops_exec.rs`.

### Deep Links (`src-tauri/src/deep_link.rs`, `src-tauri/src/commands/deep_link.rs`, `src/js/core/deep_link.js`)

- Parses `jasper://daily`, `jasper://weekly`, `jasper://monthly`, and `jasper://quarterly` (plus `obsidian://` when clicked in-app), with optional `vault=<name|id>` and validated `date=YYYY-MM-DD`.
- Dispatches `cli://deep-link` with `{ action: "periodic", vault_id, period, date }`, which `handleDeepLinkAction` routes to `openPeriodicNote(p.period, p.date || null)`.

### Obsidian Vault Import (`src-tauri/src/obsidian_import.rs`)

- Maps `"periodic-notes" => "periodic-notes"` in `map_core_plugin` alongside `"daily-notes"`.
- In `build_report` / `import_periodic_configs`:
  - Reads `.obsidian/daily-notes.json` (`format`, `folder`, `template`) into `periodic_daily_*`.
  - Reads `.obsidian/plugins/periodic-notes/data.json` (`daily`, `weekly`, `monthly`, `quarterly` objects with `enabled`, `format`, `folder`, `template`) into `periodic_<period>_*`, normalizing missing `.md` suffixes on templates.
  - Runs `vault_config::validate_config` over the imported map so invalid formats, traversal paths, or unsafe templates are sanitized.

---

## 7. Tests

- **Rust unit tests**:
  - `src-tauri/src/periodic_notes/tests.rs`: ISO week year-boundaries, locale week Sunday/Monday parity, quarter & step math, format/parse round-trips, nested `/` folders, UTF-8 formats, validation rules, and adjacent-note navigation.
  - `src-tauri/src/vault_config.rs`: `periodic_defaults_and_sanitization`.
  - `src-tauri/src/commands/templates/engine.rs`: `substitute_for_explicit_date_and_week_tokens`.
  - `src-tauri/src/cli/ops_periodic.rs`: `parse_and_execute_periodic_cli_verbs`.
  - `src-tauri/src/deep_link.rs`: `periodic_deep_links_parse_and_validate_date`.
  - `src-tauri/src/obsidian_import.rs`: `imports_daily_notes_and_periodic_notes_configs`.
  - `src-tauri/src/hotkeys/tests.rs`: verifies all 21 default hotkey entries.
- **Playwright headless tests**:
  - `src/tests/periodic-notes-headless.html` & `src/tests/periodic-notes-headless.spec.js`: tests `dtIsoWeek` / `dtLocaleWeek` / `dtQuarter` / `dtFormat`, `openPeriodicNote` across all 4 cadences, missing-template warning and disabled-cadence guard, `navigatePeriodicNote` prev/next, Settings -> Periodic notes panel + Settings Search, and the Periodic Notes sidebar calendar (including Sunday-start week alignment and `.has-note` indicators).
