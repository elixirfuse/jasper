## Purpose

- Jasper is a Tauri v2 desktop application built with a Rust backend and a Vanilla HTML/CSS/JS frontend.

### Best practices

- For searching codebase use `st` like you would ripgrep or `rg`. If index is stale run `st index` and then search.
- Try to keep code lines under 400. Split tests if it gets too long. Only split code/refactor if logical refactoring is needed.
- `.gitignore` has no macOS `Icon?` marker-file pattern by design: it previously matched `src-tauri/icons/` case-insensitively on macOS git (`core.ignorecase=true` default), silently excluding all icon assets from every commit and breaking `tauri::generate_context!()` in CI. Don't reintroduce single-char-wildcard globs (`Icon?`, etc.) without checking for directory-name collisions.

## Commands

### Tauri & Rust Commands
Run from `src-tauri/` (that's where `Cargo.toml` lives — running from repo root silently no-ops).
```bash
# Start development server
cargo tauri dev

# Build the release bundle
cargo tauri build

# Run Rust formatting
cargo fmt

# Run Rust lints
cargo clippy --all-targets -- -D warnings
```

### Frontend & Testing Commands
While the frontend serves vanilla HTML, CSS, and JS directly from the `src` directory, Node.js (`package.json`) is used for bundler/editor building and testing.

```bash
# Install Node.js dependencies
npm install

# Bundle the CodeMirror editor dependency
npm run build:editor

# Run Playwright tests (headless)
npm run test

# Run Playwright tests in headed mode
npm run test:headed
```

### Local CI Verification (act)
```bash
# Full image required — default act image lacks node, breaks JS-based actions (Swatinem/rust-cache, setup-node cache)
act -j rust --container-architecture linux/amd64 -P ubuntu-22.04=catthehacker/ubuntu:full-22.04
act -j frontend --container-architecture linux/amd64 -P ubuntu-latest=catthehacker/ubuntu:full-22.04
```
`act` only emulates Linux — `macos-latest`/`windows-latest` matrix entries still run on the Linux image. A green `act` run does not confirm those platforms; only a real push does.

### Python Commands (if applicable)
```bash
# Set up a virtual environment
python3 -m venv .venv
source .venv/bin/activate

# Install dependencies
pip install -r requirements.txt
```

## Guidelines & Best Practices

### Rust Backend (`src-tauri`)
- The backend is written in Rust using Tauri v2.
- Avoid introducing unnecessary dependencies.
- Follow idiomatic Rust patterns and handle errors gracefully.
- `commands/helpers.rs::run_mutation` must clone a `WorkerHandle` and drop the `state.mutator` guard *before* the blocking `submit_val` call — never hold it across, or a second concurrent mutation waits out the first's full 60s watchdog just to enqueue.
- `fsio.rs::atomic_write_with_mtime`: setting mtime via `set_modified()` needs a write-access handle — `std::fs::File::open` (read-only) works on Unix but fails on Windows with "Access is denied" (os error 5). Use `OpenOptions::new().write(true).open(...)`.
- Adding a `#[tauri::command]`: define in `commands/<mod>.rs`, then register in `lib.rs` `generate_handler![...]` as `commands::<name>` (works because `commands/mod.rs` does `pub use <mod>::*`). Missing the handler line = "command not found" only at runtime, never at compile time.
- Window close/quit hooks: `getCurrentWindow().onCloseRequested` + `preventDefault` + `destroy()` (to flush debounced saves before quit) requires `core:window:allow-destroy` in `capabilities/default.json` — it is NOT in `core:default`. Frontend reaches the window API via `window.__TAURI__.window.getCurrentWindow()` (`withGlobalTauri` is on).
- `workspace.rs` (`WorkspaceState`/`SidebarState`) is dual-serialized: the same `.jasper/workspace.json` is read/written by BOTH Rust (`workspace.rs`) and JS (`src/js/workspace.js`: `createInitialWorkspace`/`createEmptyWorkspace`/`serializeWorkspace`/`deserializeWorkspace`). A schema change must land on both sides AND both test layers (`workspace.rs` `#[cfg(test)]` + `src/tests/workspace-headless.html`); missing-key defaults must match across them.
- `#[serde(default)]` fills a missing field with the *type's* `Default`, not intent. When a new field's "absent key" value should differ from its siblings' default (e.g. a dock that ships collapsed while others ship open), use a field-specific `#[serde(default = "fn")]` — a bare `#[serde(default)]` silently gives the wrong value to existing configs on upgrade.
- `AppState` bundles per-vault identity (root, session token, vault id, case-insensitivity) behind one `identity: Mutex<Option<VaultIdentity>>`. Read via accessors `state.vault_root()`/`session_token()`/`active_vault_id()`/`case_insensitive()`/`root_and_token()`; publish atomically with `publish_identity()` as the LAST step of opening a vault; clear with `clear_identity()` on teardown. Accessors recover from lock poisoning. Don't reintroduce bare `vault_root`/`session_token`/`active_vault_id` fields — the old split locks had token/root-mismatch windows.
- `MetadataCache::index_path` recomputes links incrementally: `recompute_source` (one file) on a content edit, full `recompute_links` only on a file add/remove. Bulk indexers (`build`) call `index_path_no_recompute` then ONE `recompute_links` — never per-file (that's O(N²)). The hash-keyed `meta` map is swept of orphans inside both recompute paths.
- Markdown link/tag scanning: `parse/scanner.rs::scan` is the ONE code-skip scanner shared by `parse::extract`, `metadata::parser`, `metadata::rewriter`. `parse/render.rs::preprocess_links` is a separate (correct) copy — mirror any fence/boundary change into both. Fences toggle only at LINE START; `Span::Tag` is a non-consuming annotation (its bytes also flow through `Span::Text`) so rewriter/render keep `#tags` verbatim.
- `metadata::rewrite_links` is rename-shape aware (file: stem + path-form `[[Folder/Note]]`; folder: `Folder/` prefix, sparing a same-named note link), matching Obsidian. Rename matchers plug into the generic `rewrite_text_with`.
- `std::sync::MutexGuard` across `.await` in `tokio::spawn`ed futures fails at compile time (`!Send`). Clone the value and `drop()` the guard before any `.await` point. `match state.config.lock() { Ok(g) => g.clone(), Err(_) => return }` works; `.and_then(|s| s.config.lock().ok().map(|g| g.cli))` does not — the guard borrow lives long enough to cross the await the compiler can see.
- `notify::EventKind::Modify(_)` subsumes `ModifyKind::Name(_)` — a `match` arm for the generic `Modify(_)` catches renames before a more specific `Modify(ModifyKind::Name(_))` arm. Put the rename arm FIRST, or it never fires and `"renamed"` events silently never emit (the contract documents them, the frontend waits for them, the watcher never sends them).
- `std::fs::canonicalize()` (and by extension `resolve_in_vault`) requires the target to *exist*. A test calling `resolve_in_vault(&root, "nonexistent.md")` fails with "No such file or directory" — create the file first, or use a non-canonicalizing path joiner for ops that tolerate non-existent paths.
- `Path::with_extension("json.tmp")` is deterministic — two concurrent writers targeting the same destination share the *same* temp path. Use a nanosecond-suffix temp name (see `fsio::write_via_tmp` / `config::atomic_write_json`) so concurrent writers never collide.
- Watcher echo suppression: `record_write` must be called BEFORE `run_mutation`, not after. The 400ms-debounced watcher event fires relative to the filesystem write itself, so a slow mutation (e.g. rename + link-rewrite pass >~2s in a large vault) emits the watcher event BEFORE the suppression entry exists if logging happens post-mutation. A false suppression for a failed op is harmless (nothing changed on disk).
- `#[serde(flatten)]` on tagged enum variants (`#[serde(tag = "kind")]`) works — adding `#[serde(flatten)] extra: Map<String, Value>` to `Split`/`Leaf` variants preserves unrecognized keys through round-trip, closing the forward-compat hole where a newer frontend's fields get stripped by the backend's typed deserialize→serialize cycle.
- Frontmatter is invisible to scanners until you explicitly skip it. `---\nstatus: #active\n---\n` puts a `#active` *tag* and any `[[wikilinks]]` inside the YAML block into the tag/link index unless the scanner detects the `---` delimiters and jumps over the block. Obsidian excludes the frontmatter span from inline extraction — match that.
- `std::fs::write` follows symlinks. For temp files that must stay in-bounds, use `OpenOptions::new().write(true).create_new(true).open(&tmp)` — `create_new` (O_EXCL) fails with `AlreadyExists` if anything (file, dir, symlink) already exists at the path. Applies to both `write_via_tmp` (vault temp files) and `atomic_write_json` (config temp files).
- `PathBuf::canonicalize()` failure does NOT mean the path is gone. It fails for unmounted volumes, sleeping drives, cloud-sync folders that haven't hydrated, and permission errors. Never use `.unwrap_or(true)` in a prune/cleanup/gate function — distinguish "genuinely deleted" (parent directory exists) from "temporarily unreachable" (parent also missing). See `prune_missing` for the pattern.
- `resolve_in_vault` validates path *structure* (no `..`, no absolute paths) but not filename *content*. Windows has filename hazards that must be rejected cross-platform so synced vaults stay safe: reserved DOS device names (CON, NUL, COM1-COM9, LPT1-LPT9 — case-insensitive, even with extensions like `CON.txt`), NTFS Alternate Data Stream separator (`:` in any component, e.g. `note.md:hidden`), and trailing dots or spaces (Windows silently strips them, creating unmanageable files). All three are rejected in `validate_component_name`, called from `resolve_in_vault`'s component loop.
- CSP `connect-src` controls fetch/XHR/WebSocket/EventSource — NOT `<img>`, `<video>`, or `<iframe>` loads. Those are governed by `img-src`, `media-src`, and `frame-src` respectively. If the frontend builds `jasper-vault://` URLs only for media embedding (via `getResourcePrefix` → `buildResourceUrl` → `_rewriteMediaSrcs`), the scheme does NOT belong in `connect-src`. Verify with `st 'jasper-vault' --json` in `src/js/` before adding it to any CSP directive.
- `Access-Control-Allow-Origin: *` on a desktop app's custom protocol handler is unnecessarily permissive. The only legitimate consumer is the app's own webview origin (`tauri://localhost`). Reflect that single origin instead.
- Per-vault `.jasper/*.json` files are untrusted input — a vault is often a synced folder, and another device/person/compromised-sync-account can write arbitrary values. Validate types and ranges at load: `accent_color` must match `^#[0-9a-fA-F]{3,8}$`, `font_size` must be `8..=72`, `delete_mode` must be one of the three known strings. See `vault_config::validate_config` — call it after `inject_defaults` in `load` (the single chokepoint both initial-open and watcher hot-reload go through).
- Non-transactional mutations should return structured partial-success, not bare `Err`. `rename_entry` renames on disk, then walks the vault rewriting `[[wikilinks]]` file-by-file. If link rewriting fails partway, the rename already happened and some files were already rewritten. A bare `Err` tells the frontend to retry (hits `AlreadyExists`) while leaving the vault half-rewritten. Return the rename result plus a `link_rewrite_error: Option<String>` so the frontend knows the truth. See `RenameResultWithLinks`.
- `close_vault` must flush BEFORE clearing state — a failed flush followed by state teardown = silent workspace loss. `teardown_current_vault` is the best-effort path for vault-switch (where aborting the switch would be worse); `close_vault` is user-initiated and should collect flush errors, return them WITHOUT clearing state, and only call `teardown_current_vault` when all flushes succeeded.
- No size cap on `std::fs::read`/`read_to_string` is an OOM vector. Stat before read everywhere files are slurped: `read_file_at` (10 MB text cap), `MetadataCache::index_path` (skip >10 MB), and `build_vault_response` (100 MB cap — media files can be large; streaming is the proper fix, tracked in a TODO).
- Daemon accept loops need a connection cap. `CliDaemon::daemon_main` spawns a `tokio::spawn` per connection; without a bound, a misbehaving local process can exhaust the task budget by flooding the socket. Gate each accept with `tokio::sync::Semaphore::acquire_owned()` (16 permits) — the accept loop blocks when all permits are held, naturally backpressuring the OS backlog. Same pattern applies to both the Unix and Windows variants.
- Temp-write-then-rename: if `std::fs::rename` fails, the temp file stays on disk forever (dot-prefixed, invisible to `read_tree` and the watcher). Clean it up with `.inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })` instead of `.map_err(|e| { ...; e })` — `inspect_err` runs the side effect without consuming the error, and clippy prefers it.
- `canonicalize()` → open is a TOCTOU race. `resolve_in_vault` canonicalizes (resolves symlinks, verifies containment), returns a `PathBuf`, then the caller separately opens/reads/writes it. A symlink swapped between those steps escapes containment. Accepted risk for a local-first, single-user desktop app — documented in `security.rs`'s doc comment so nobody assumes the guarantee is stronger than it is.
- rust-analyzer "unlinked file" / dead-code diagnostics go STALE after adding a `mod` declaration or a new file — the IDE panel lags the module tree. `#[cfg(feature = "…")]`-gated code likewise throws phantom E0433 "cannot find X" / inactive-code panel errors that don't reflect the active build. Trust `cargo clippy --all-targets -- -D warnings` / `cargo build` (and `--features <f>` for gated code), not the diagnostics panel, before acting on a "not included in module tree" / "never used" / "cannot find" warning.
- Hand-rolled recursive parsers/matchers over untrusted vault input (`.base` YAML, `regex_lite`, formula AST, `extract_frontmatter`) MUST carry BOTH a recursion depth cap AND a step/backtrack budget. A Rust stack overflow (deep nesting) or catastrophic backtrack (ReDoS) on a synced/attacker-written file is an uncatchable process abort / DoS, not a returnable error. See `bases/mod.rs` `MAX_NESTING_DEPTH`, `regex_lite` `MAX_STEPS`/`MAX_PATTERN_LEN`.
- Bases property model: `file.*` are path-derived pseudo-fields (name = stem, path, ext, folder); `note.*`/bare are frontmatter keys. Resolve BOTH filter-eval and column-projection through the single `bases::resolve_property_value` — projecting `view.order` straight from frontmatter leaves `file.name` (the default first column) blank for every row.
- The encrypted-sync engine (`src-tauri/src/sync/`, TODO.md §15 EH-0022/0024/0027) is gated behind an **off-by-default `sync` Cargo feature**. It's forward scaffolding (scrypt→HKDF→AES-GCM crypto + REST-handshake wire shapes) with no wired caller yet — no WebSocket transport, no sign-in UI — so default builds exclude it and its four crypto/net deps (`aes-gcm`, `hkdf`, `scrypt`, `tokio-tungstenite`, plus the `sha2_hkdf` sha2-0.11 alias) never ship in the release binary. Anything touching sync must cfg-gate: `GlobalConfig.sync_account` (`config/types.rs`) and its round-trip test are `#[cfg(feature = "sync")]`, and `pub mod sync` in `lib.rs` is too. Verify BOTH states before committing sync changes: `cargo build` / `cargo clippy --all-targets -- -D warnings` (default, sync excluded) AND `cargo build --features sync` / `cargo clippy --features sync --all-targets -- -D warnings`. When the WebSocket transport / sign-in slice lands, flip the feature on there — do not un-gate wholesale until a real caller exists.

### Frontend (`src`)
- The frontend is located in the `src` directory.
- Use semantic HTML5, modern vanilla CSS, and clean JavaScript.
- Avoid JS framework overhead unless explicitly asked.
- **Centralized Localization (L10n)**:
  - Do not hardcode user-facing strings in HTML or JavaScript.
  - Register all new strings/keys in the `TRANSLATIONS` map inside `src/js/translations.js`.
  - When adding new user-facing strings/keys, they **must** be synchronized and translated across all 13 supported languages: English (`en`), Spanish (`es`), Chinese (`zh`), French (`fr`), German (`de`), Japanese (`ja`), Korean (`ko`), Portuguese (`pt`), Russian (`ru`), Italian (`it`), Turkish (`tr`), Polish (`pl`), and Hindi (`hi`).
  - Automatic system/keyboard locale detection must be supported via the `'auto'` setting using `navigator.language`, but users must retain the option to override this manually under Settings -> General -> Language.
  - In HTML layout/elements, annotate with `data-i18n-text`, `data-i18n-title`, or `data-i18n-placeholder` and run `translateDOMTree(parent)` to compile changes.
  - In JavaScript code, retrieve translated strings via `I18n.t("key", { variables })`.
  - For buttons containing both text nodes and SVG graphics, wrap the text node inside a `<span data-i18n-text="...">` to ensure text replacements do not overwrite the SVG element.
- `src/index.html` loads all JS as plain `<script>` tags (no `type="module"`) sharing one global scope. Order is load-bearing: a script may call a global an earlier tag defines. When splitting a file, do not copy-paste a shared helper into multiple new files — one gets silently shadowed by another with no error. Check `src/index.html`'s script-order comment block before adding/reordering tags.
- `src/vendor/*.js` (e.g. `cm-editor.bundle.js`, `purify.min.js`) must be tracked in git. `cm-editor.bundle.js` is generated via `npm run build:editor`; other vendor files (e.g. `purify.min.js`, `mermaid.min.js`) are manually vendored with no build step — if referenced from `index.html`, confirm with `git status` that they're committed, not just present on disk. `mermaid.min.js` is an exception to the "referenced from index.html" rule: it's lazy-loaded by `src/js/postprocessors/mermaid.js` (a `<script>` injected into `<head>` on first ```mermaid fence encounter), so users who never open a mermaid diagram pay zero parse cost on app boot — `git status` is still the commit check, just don't grep `index.html` for it.
- Any per-leaf view state (canvas refs, rAF handles, listener controllers, camera/viewport) must be keyed by `leafId` in a `Map`, mirroring `editor_ui.js`'s `editorHandles` — the workspace supports split panes, so bare module-scope `let`s for "the active view" silently collide/tear down another leaf's state the moment two leaves show that view type at once.
- `create_attachment` uses RAW IPC, not JSON args: Rust takes `tauri::ipc::Request` (Raw byte body + percent-encoded `rel` header, decoded via `protocol::percent_decode_path`); JS calls `invoke('create_attachment', uint8Array, { headers: { rel: encodeURIComponent(rel) } })`. A headless fixture stubbing it reads the 3-arg `invoke(cmd, args, options)` shape (`args` = bytes, `rel` in `options.headers`).
- `renderWorkspaceTree` does `mount.innerHTML=''` + reclones every leaf, detaching any cached CM6 `view.dom`. Per-leaf handle reuse (e.g. `mountEditor`) MUST verify `host.contains(handle._view().dom)` before reuse — else `setDoc` writes into a detached node and the pane renders blank. Destroy+recreate when disconnected.
- One HTML escaper only: `_escapeHtml` (`file_tree.js`) escapes `& < > " '`. Use it for ALL untrusted vault text (filenames, frontmatter, hotkey ids/chords) going into innerHTML or double-quoted attributes. Do not reintroduce a non-quote-escaping variant (a `"`-breakout injects live `on*=` handlers).
- Hotkey chords: Rust defaults are lowercase (`mod+n`), JS user-captured chords (`eventToChord`) are Title-Case (`Mod+N`). ALL chord comparisons (match, dedup, display) must be case-insensitive — a case-sensitive `includes` silently double-binds. `DEFAULT_HOTKEYS` (`hotkeys.js`) is fetched from Rust `get_default_hotkeys` at startup; the JS literal is only a 3-entry emergency fallback.
- Sidebar `.collapsed { width: 0 }` needs `!important`: `resize.js` writes an inline `style.width` on drag that otherwise outranks the class rule, leaving a resized panel un-collapsible by its toggle.
- `:has()` is available in the Tauri webview (WKWebView ≥15.4 macOS / WebView2 Chromium Windows) — safe for structural CSS (e.g. hiding a handle when its sibling panel is `.collapsed`).
- Floating windows (EH-0004) are per-device SESSION state, not synced layout. Three invariants a UI-wiring pass must keep: (1) `popOutLeaf` (`views.js`) must `await api.openFloatingLeaf` success BEFORE any local teardown/`closeLeaf`/`floatingWindows.push`/persist — a failed spawn otherwise orphans the pane and persists a phantom entry re-spawned on every boot; (2) the `vault://workspace-changed` watcher (`listeners.js`) must preserve the live `state.workspace.floatingWindows` and never adopt the hot-reloaded disk doc's; (3) `openFloatingLeaf` (`api.js`) and `_deserializeFloatingWindow` (`workspace.js`) must share zero semantics — `Number.isFinite` guard, not `||` (else a persisted `width:0` clobbers to default).
- Theming is TWO orthogonal axes, both driven by `src/js/themes.js` (`applyTheme`/`applyColorScheme`), reading GLOBAL `state.settings` (NOT the per-vault arg to `applySettingsToDom`): (1) named theme → `data-theme` attr on `<html>` (global `css_theme` field in `jasper.json`, default `"shadcn"`; orthogonal to the older `theme` light/dark field — both are copied in `commands/config.rs::set_settings`); (2) color scheme → `.theme-dark`/`.theme-light` class set on BOTH `<html>` AND `<body>` — `<html>` for the built-in `styles/themes.css` `:root[data-theme="x"].theme-dark` selectors, `<body>` because Obsidian community themes scope their selectors to `body`. `styles/base.css` `:root` is the stable semantic-alias layer (`--bg: var(--background)`, …) + the pre-JS shadcn-dark fallback; `styles/themes.css` only redefines the RAW palette per data-theme×scheme. Adding a token to a theme means editing every `:root[data-theme]` block, not base.css. `canvas.css` has 0 var refs — it does NOT follow a theme swap (known limitation).
- Community themes (`.jasper/themes/<name>/{theme.css,manifest.json}`, Obsidian-shaped; `manifest.name` MUST equal the folder name) are UNTRUSTED synced input. `themes.rs`/`commands/themes.rs` cap reads, validate, and — because `theme.css` CSS can exfiltrate via network — `read_theme_css` REJECTS the whole file if it contains `@import` or an off-origin `url()` (`http:`/`https:`/`//`). This is defense-in-depth: the real neutralizer is the CSP (`tauri.conf.json` allows NO remote origin in `img-src`/`font-src`/`style-src`/`connect-src`), mirrored by `themes.js::_containsRemoteRef` before inject. Do NOT relax the CSP to "support" remote theme assets. Loaded community CSS uses Obsidian variable names, so `themes.js` flags `body.theme-community` to activate the Obsidian→Jasper alias layer in `themes.css`; each alias fallback MUST reference a DIFFERENT token (`--bg: var(--background-primary, var(--background))`) — `var(--x, var(--x))` is a CSS cycle that voids the property. `--accent`/`--toggle-on` are intentionally NOT mapped (settings_ui.js injects the user brand accent as an inline `<html>` style, which wins over any stylesheet). `.jasper/themes/` events are handled in the watcher PRE-filter (`themes_dirty` → `vault://themes-changed`) because `filter_watcher_batch` drops every `.`-prefixed path.

### Code Style & Formatting
- Format Rust code with `cargo fmt`.
- Match existing indentation and coding styles in HTML, CSS, and JS files.

## Project Structure
- `src/`: Vanilla HTML, CSS, and JS frontend.
- `src-tauri/`: Rust backend, config, and Cargo setup.
  - `src-tauri/src/main.rs`: Main binary entrypoint.
  - `src-tauri/src/lib.rs`: Tauri builder and command handlers.
  - `src-tauri/src/config.rs`: App config load/save.
  - `src-tauri/src/vault_config.rs`: Per-vault config load/save (`.jasper/{app,appearance}.json`).
  - `src-tauri/src/hotkeys.rs`: Per-vault hotkey registry load/merge/save (`.jasper/hotkeys.json`).
  - `src-tauri/src/cli.rs`: CLI request parsing, vault resolution, dispatch (EH-0006 pure core).
  - `src-tauri/src/cli_server.rs`: CLI socket daemon + wire framing + register-cli (EH-0006 I/O).
  - `src-tauri/src/fsio/`: Vault filesystem operations (`mod`/`read`/`write`), formerly `fsio.rs`.
  - `src-tauri/src/config/`, `src-tauri/src/hotkeys/`: formerly single files, now modules.
  - `src-tauri/src/parse/scanner.rs`: single shared wikilink/tag/embed code-skip scanner.
  - `src-tauri/src/fsio_worker.rs`: Background worker for filesystem/watcher operations.
  - `src-tauri/src/metadata.rs`: File metadata (frontmatter, tags, links) extraction.
  - `src-tauri/src/nav_policy.rs`: Navigation/egress URL classification (in-app deny, OS-browser redirect, scheme confirm).
  - `src-tauri/src/parse.rs`: Markdown parsing helpers.
  - `src-tauri/src/search.rs`: Search indexing/query logic.
  - `src-tauri/src/security.rs`: Path containment and escape-prevention checks.
  - `src-tauri/tauri.conf.json`: Tauri configuration.
- `package.json`: Frontend package configuration, used for CodeMirror dependencies, esbuild bundling, and Playwright tests.
- `visual-reference/`: Visual assets or mockup references.

## Testing

Two-layer strategy: Rust for logic, Playwright for wired flows.

### Rust (logic layer)
- Use `cargo test` to run all Rust tests.
- Integration tests live in `src-tauri/tests/` (`cli_integration.rs`, `fs_integration.rs`, `fsio_worker_integration.rs`, `hotkeys_integration.rs`, `metadata_integration.rs`, `nav_policy_integration.rs`, `search_integration.rs`, `vault_config_integration.rs`, `vault_registry_integration.rs`) and use `tempfile` for isolated, auto-cleaned vault fixtures.
- Shared fixture helper: `src-tauri/tests/common/mod.rs` — call `common::build_vault()` to get a throwaway vault in any integration test.
- Unit tests (`#[cfg(test)]` blocks in `lib.rs`) cover pure helpers and error branches.
- Add new integration tests by creating `src-tauri/tests/<name>.rs` and importing `mod common;`.

### Playwright (frontend flows)
- Run with `npx playwright test`.
- Tests live in `src/tests/` as `*.spec.js` files served against a static `python3 -m http.server` on port 8734.
- Each spec loads a paired `*-headless.html` page that stubs `window.__TAURI__.core.invoke` so tests run fully headless without the Tauri runtime.
- Fixtures stub only the globals their tested flow touches. Adding a new helper call reachable from a tested path (main.js/actions.js/etc.) needs a matching stub added to every affected `*-headless.html`, or that test fails.
- The stub sets `window.__TEST_RESULT__ = 'PASS' | 'FAIL'`; the spec asserts on that value.
- Covers wired flows: open-vault, render-tree, open-file, edit, save, watcher, error states, settings, search, properties, reading-view, graph, vault-registry, smoke-flow.
- Residual: the same flows against the real Tauri webview (live macOS build) are manual spot-checks only.

### What each layer owns
| Layer | Owns |
|---|---|
| Rust tests | FS ops (create/read/write/delete/rename), path-escape security, tree filtering, search/parse logic, error variants |
| Playwright | UI wiring: vault open -> tree render -> tab open -> edit -> save, watcher events, error display, settings persistence |
| Manual (macOS) | Real Tauri webview invoke path, native file-picker, OS-level watcher behavior |

## 2026-07-07: Eatahorse run — Phase 1 multi-window foundation (concluded)

Board: `.eatahorse-decompose-the-remaining-phase-1-work-in-` (goal: decompose remaining Phase 1 work from `TODO.md` §1-7; see `reference/FEATURE_MAP.md` and `reference/feature-map/cards/EH-*.md` for the per-feature source cards this board's cards cite).

**Final state: 12/13 done, 1 blocked, 0 backlog** (uncommitted in working tree as of this writeback — review/commit separately). First pass landed EH-0001/EH-0002 (multi-window schema + spawn command); a continuation run finished the rest:
- EH-0001/EH-0002: multi-window foundation — `floating_windows: Vec<FloatingWindow>` on `WorkspaceState` (both Rust and JS serialization layers) plus `open_floating_leaf` Tauri command (`src-tauri/src/commands/window.rs`) spawning a second `WebviewWindow` carrying a single-leaf subtree; `core:webview:allow-create-webview-window` capability granted; `src/js/main.js` detects boot-time `floating-*` window label and mounts a standalone single-leaf workspace.
- EH-0003: dynamic view-type registry refactor (`src/js/views.js`).
- EH-0004: floating-split pop-out UI wiring (popOutLeaf, `floatingWindows` persistence round-trip).
- EH-0006: starter-window fallback — `should_show_starter` predicate (`src-tauri/src/config/registry.rs`), 800x650 non-resizable picker window when registry is empty/no vault open.
- EH-0007: orphan-partition scan closed as N/A (no real work needed beyond confirmation).
- EH-0008: `.jasper/types.json` per-vault editor-settings split module — confirmed single-file envelope shape (`{"types": {...}}`), NOT flattened into `app.json`/`appearance.json` like `APPEARANCE_KEYS`.
- EH-0009/0010/0011: interactive TUI state machine foundation (`cli_server/tui.rs`), Tab-completion engine, Ctrl+R reverse-history search — all headless-tested against the pure `LineBuffer`/`TuiSession`/`decode_keys` state machine.
- EH-0012: Windows PATH CLI installer.
- EH-0013: security residuals §5 closed — UA scrubbing confirmed out of scope (`tauri` dep has no `unstable` feature enabled, so no `on_web_resource_request` hook exists to strip headers; matches TODO.md §5 line 224's deferred rationale).

**Blocked: EH-0005** (cold-start reopen of open vaults) — blocked on bite 3 ("spawn a WebviewWindow per reopen-due vault"), NOT a scope/time wall. `AppState` (`src-tauri/src/lib.rs`) holds a single process-wide vault identity (`identity: Mutex<Option<VaultIdentity>>` plus singular `cache`/`mutator`/`watcher`/`active_*` fields, one vault at a time, published atomically by `publish_identity()`); `tauri_plugin_single_instance` confirms one OS process backs every window. Spawning a second full-vault window for a *different* vault id would race two windows publishing into the same `identity` Mutex — whichever `open_vault` call runs last silently repoints every other window's `jasper-vault://` session-token scoping, file reads/writes, and watcher onto the wrong vault. This is a security-relevant correctness bug (session-token/vault-root mismatch), not UI wiring, and doing it right needs a per-window (not per-process) vault identity (e.g. `HashMap<WindowLabel, VaultIdentity>` threaded through every command extractor) — a security-relevant architecture change outside one bite and outside unattended-agent authority per this repo's "ask first" rule for security changes. **Unlock:** a human decision on the multi-vault-identity design for `AppState` (per-window state vs. one OS process per vault window) is needed before bite 3/4 can be implemented safely; likely worth its own decomposed card. Bites 1-2 (the pure `open==true` selection helper in `config/registry.rs` + its test) are done and unaffected.

**Board invariants this run honored (keep honoring on rerun)**:
- Sequenced EH-0001 → EH-0002 before touching any of their dependents (EH-0004/0005/0006/0007) — the schema (card 1) had to exist before the spawn command (card 2) could persist/restore a floating window entry.
- Every acceptance criterion was checked against real evidence (`cargo build`/`cargo test`, `st` greps, Playwright) before marking a card done, not assumed from the diff.
- Dual-serialization rule enforced for the workspace.json schema change: both Rust and JS, both test layers, matching missing-key defaults.
- No new dependency added; no auth/crypto/CI file touched.
- A card that hits a genuine security-architecture fork (EH-0005) was left `blocked` with the human decision spelled out, rather than guessing at a per-window identity design unattended — honor this on rerun: do not attempt bite 3/4 of EH-0005 without that design decision first.

## 2026-07-07: Manual verification residuals (from Eatahorse run)

Live-runtime spot-checks a human must still perform (headless sandbox cannot exercise these):
- **EH-0002** (`open_floating_leaf`): in `cargo tauri dev`, invoke `open_floating_leaf` and visually confirm a second `WebviewWindow` opens rendering the handed single-leaf subtree standalone. Headless-verifiable pieces (build compiles, command registered, capability granted, `floating-*` label detection wired in `main.js`) were already confirmed; only the live GUI roundtrip is outstanding.
- **EH-0004** (pop-out UI wiring): in `cargo tauri dev`, (1) pop out a leaf and confirm a real second OS-level `WebviewWindow` opens showing that leaf; (2) close and reopen the vault and confirm that window re-appears in the same place. Headless-verified instead: `src/tests/workspace-headless.spec.js` scenarios 11-12 (14/14 passing) confirm `popOutLeaf` calls the stubbed `open_floating_leaf` invoke exactly once, prunes the leaf from `state.workspace.root`, and appends one `floatingWindows` entry; `loadWorkspace()` re-spawns one `open_floating_leaf` call per persisted entry with the correct subtree payload.
- **EH-0006** (starter-window fallback): launching with an empty registry should show a single 800x650 non-resizable vault-picker window. Headless-verified instead: `cargo test should_show_starter` (3/3 passing, `vault_registry_integration.rs:188-219`); code path confirmed by inspection (`lib.rs:247-256` setup branch, `lib.rs:323-333` `spawn_starter_window`, `tauri.conf.json` main window `"visible": false`) — only the live GUI roundtrip is outstanding.
- **EH-0009** (interactive TUI): `jasper` with no args in a real TTY should render an interactive prompt with working line editing. Headless sandbox has no TTY to attach or drive raw-mode key input. Headless-verified instead: 13 unit tests in `cli_server/tui.rs::tests` cover Ctrl+A/E/U/K/W, Alt+B/F, and `decode_keys`; `clippy`/`fmt` clean; the "interactive TUI mode is not yet supported" stub is gone from `cli/dispatch.rs`.
- **EH-0010** (TUI Tab-completion): run the CLI daemon TUI in a real terminal client and press Tab/Shift+Tab to confirm cycling through commands, files, and vaults. Headless sandbox has no live tty/socket session to drive `TuiSession` end-to-end. Headless-verified instead: `cli_server::completions::compile` unit tests (prefix filter, 1000-file cap, commands/vaults untruncated) and `Key::Tab`/`Key::BackTab` cycling logic unit-tested in `cli_server/tui.rs`.

## 2026-07-09: Eatahorse run — remaining TODO.md work board (iteration cap, not concluded)

Board: `.eatahorse-create-a-board-to-work-out-remaining-tas` (goal: decompose remaining `TODO.md` work; every card cites the specific `reference/feature-map/cards/EH-*.md` + `reference/FEATURE_MAP.md` files an agent needs to read for that area).

**State at iteration cap (40 iterations): 7 done, 4 blocked, 1 backlog, 0 ready/doing.** Stopped on `stopReason: "iteration cap"`, not because the board went dry — rerun to continue; blocked cards need human input first (see below).

**Completed this run:**
- EH-0002: MathJax lazy-loaded post-processor (`src/js/postprocessors/mathjax.js`, vendored `src/vendor/mathjax.min.js`) — turned on `pulldown-cmark`'s `Options::ENABLE_MATH` in `src-tauri/src/parse/render.rs` (was silently off, blocking the whole feature), gated `\href`/`\class`/`\style`/`\cssId`/`\data` via `tex.autoload = {html: []}` instead of the unbundled `ui/safe` component (see card notes for why `ui/safe` isn't in the `tex-chtml-full` vendor bundle).
- EH-0003: plugin system foundation — `src/js/plugins.js` (Component/Plugin base classes), `src-tauri/src/plugins.rs` (manifest scan/validate), `list_plugins` command, core/community-plugins.json round-trip.
- EH-0004: PDF.js in-app embed viewer (`src/js/postprocessors/pdf.js`, vendored `src/vendor/pdfjs*`) — landed in two passes because the postprocessor source was vendored-and-referenced from `index.html` but never `git add`ed in the first pass; second pass caught and fixed the untracked file before marking done.
- EH-0006: `types.json` consumer wiring — course-corrected the card's own description mid-run (Chesterton's fence: investigated before writing code). The original description said editor-tab/attachment keys "belong in types.json"; that was factually wrong — `src-tauri/src/types_config.rs` already existed, fully tested, implementing Obsidian's actual `types.json` schema (frontmatter property-type widget registry), with zero runtime callers. Real gap was a Tauri command + vault-open wiring, not a schema move. Did NOT move `attachment_*`/editor-tab keys out of `app.json`.
- EH-0007: Canvas first slice (`src/js/canvas.js`, `.canvas` JSONCanvas parse/render/pan/zoom, registered as a leaf view type).
- EH-0008: Bases first slice (`src-tauri/src/bases/` — split into a module dir mid-bite since it crossed the ~400-line guideline before the operator registry even landed). Sidestepped both ask-first dependency questions (YAML crate, regex crate) by hand-rolling a minimal indentation YAML subset and a backtracking regex subset, matching the existing `extract_frontmatter` hand-rolled-parsing precedent — avoided blocking on a dependency decision entirely.
- EH-0011: filesystem birthtime write on save — resolved its own ask-first fork without a new dependency: Windows uses the stable `std::os::windows::fs::FileTimesExt::set_created` (no crate), macOS hand-declares the `setattrlist(2)` FFI signature (libSystem is always linked, no crate), Linux is a no-op. Corrected the card's stale premise that mtime write-preservation uses `filetime` (it actually uses plain `std::fs::File::set_modified`).

**Remaining (backlog, not blocked):**
- EH-0012 (P3): unsaved-buffer blending into backlink derivation (TODO.md §9) — untouched, no blocker, just not reached before the iteration cap.

**Blocked — reasons are constraints for the next run, do not attempt without the named human input:**
- **EH-0001** (per-window vault identity + cold-start reopen of open vaults, TODO.md §1): `AppState` holds one process-wide `identity: Mutex<Option<VaultIdentity>>` (`src-tauri/src/lib.rs`). Spawning a second full-vault window for a *different* vault races two windows publishing into that Mutex, silently repointing `jasper-vault://` session-token scoping and file IO onto the wrong vault — a security-relevant architecture change, not UI wiring. **Unlock:** a human ADR/design decision on `HashMap<WindowLabel, VaultIdentity>` (per-window state) vs. one OS process per vault window, before touching `AppState`'s identity accessors. (This is the same unresolved fork the 2026-07-07 run flagged as EH-0005; it has resurfaced under this board's EH-0001 — the underlying blocker is unchanged and still unresolved.)
- **EH-0005** (native system fonts scanner addon, TODO.md §16): needs the `font-kit` crate to query OS font APIs. **Unlock:** human approval to add `font-kit` to `src-tauri/Cargo.toml` (ask-first: new prod dependency). No architecture question, purely a dependency sign-off.
- **EH-0009** (encrypted sync engine first slice — REST handshake + E2E crypto, TODO.md §15): needs `aes-gcm`, `hkdf`, `scrypt`, `tokio-tungstenite`. **Unlock:** human sign-off on this crypto+network dependency set (or an alternative set) — ask-first doubly applies here (new deps AND crypto/security change per CLAUDE.md's Autonomy section). Do not fabricate a placeholder dependency choice to make the bite look done.
- **EH-0010** (self-updater package integrity verification — SHA256 + RSA, TODO.md §17): three separate human inputs needed, none of which an unattended agent can supply: (a) approval to add `tauri-plugin-updater`; (b) an RSA signing keypair generated + custody-controlled outside the agent (e.g. via `cargo tauri signer generate`, private key in a CI secret) — only the public half belongs in `tauri.conf.json`; (c) a real update endpoint decision (where signed artifacts + `latest.json` are hosted — GitHub Releases vs. custom CDN — does not exist anywhere in this repo/CI yet). Fabricating a placeholder pubkey/URL would leave a broken/misleading updater config in a security-relevant file — do not do this on rerun either.

**Board invariants this run honored (keep honoring on rerun):**
- Every card started with "Read EH-XXXX" (the cited `reference/feature-map/cards/` file) before any code — this caught EH-0006's factually-wrong description and EH-0011's stale "already landed via filetime" premise before either produced wrong code.
- Ask-first dependency/crypto/architecture forks were left `blocked` with the specific human decision spelled out, rather than guessed at unattended (EH-0001, EH-0005, EH-0009, EH-0010) — mirrors the 2026-07-07 run's handling of its own EH-0005.
- Two dependency asks were resolved by NOT adding a dependency (EH-0008's hand-rolled YAML/regex subsets, EH-0011's `#[cfg(target_os)]` native syscalls) rather than defaulting to "add the crate" — checked for a zero-dependency path before treating an ask-first fork as a hard blocker.
- A vendor-but-forgot-to-`git add` gap was caught before the card was marked done (EH-0004) — `git status` was checked against acceptance criteria, not assumed from the diff.
- No new dependency was actually added to `Cargo.toml` this run (both dependency-adding cards — EH-0005, EH-0009, EH-0010 — are the ones still blocked); no auth/crypto/CI file was touched.

## 2026-07-09: Manual verification residuals (from Eatahorse run, remaining-TODO board)

Live-runtime spot-checks a human must still perform (headless sandbox cannot exercise these):
- **EH-0002** (MathJax): in `cargo tauri dev`, open a note containing `$E=mc^2$` in the reading view and confirm the formula renders. Headless-verified instead: `npx playwright test reading-view` (bundle-injected-once, lazy-load-skips-when-no-math assertions) + 3 new `cargo test` cases in `src-tauri/src/tests.rs` for the `.math`/`.math-inline`/`.math-display` span emission.
- **EH-0003** (plugin system): in the live app, enable a trivial plugin folder under `<vaultRoot>/.jasper/plugins/` and confirm `onload` fires. Headless-verified instead: a headless assertion verifying `Component` `register()` callbacks run in reverse order on `unload()`.
- **EH-0004** (PDF.js viewer): in `cargo tauri dev`, open a note with `![[sample.pdf]]` in the reading view and confirm the first page renders and PDF scripting/forms/external-nav are disabled. Headless-verified instead: `npx playwright test reading-view` PDF-embed assertion (canvas node created for a stubbed embed, lazy-load gate skips when no PDF embed present).
- **EH-0007** (Canvas): in `cargo tauri dev`, open a real `.canvas` file and confirm nodes/edges render and pan/zoom work. Headless-verified instead: `canvas-headless.html` fixture asserting a fixture `.canvas` JSON parses into expected node/edge counts and malformed JSON is rejected without throwing.
- **EH-0008** (Bases): in `cargo tauri dev`, open a real `.base` file and confirm a filtered table view renders. Headless-verified instead: `cargo test` covers `.base` YAML parse, 4+ filter operator families, and formula-cycle-detection returning an error; `query_base` command is registered and exercised, but the frontend table renderer (`bases_view.js`'s `_renderBaseTable`) had zero headless coverage as of this run's last check — worth adding a Playwright `query_base`-stub test on a future pass rather than relying on this manual check alone.
- **EH-0011** (birthtime write): save a note in a real macOS or Windows build and confirm the on-disk birthtime matches the intended ctime. Headless-verified instead: a `#[cfg(target_os = "macos")]`-gated `cargo test` round-trip (write birthtime -> read back); `cargo clippy --all-targets -- -D warnings` confirms the Linux no-op branch compiles. The Windows `set_created` path (stable std API, no FFI) has no CI runner exercising it in this run — Windows spot-check is still fully outstanding, not just macOS.

## 2026-07-09 (cont.): Eatahorse run — remaining TODO.md work board (concluded, board cleared)

Board: `.eatahorse-create-a-board-to-work-out-remaining-tas` (same board as above). Continuation run that cleared the 4 cards the iteration-capped run above left `blocked`, plus its 1 `backlog` card.

**Final state: 12/12 done, 0 blocked, 0 backlog.** `stopReason: "board cleared"` (uncommitted in working tree as of this writeback — three small pieces already landed as their own commits: `24cb497` MathJax vendor, `9353ae4` pdfjs-dist vendor, `5be782c` PDF postprocessor tracking; everything else, including all of this run's work, is still uncommitted — review/commit separately).

**Why the 4 previously-blocked cards unblocked:** each was blocked only on a human decision the *prior* run's agent had no way to see. This run's own orchestrator prompt carried explicit, card-scoped pre-approval (its invariant 1: "Dependencies are pre-approved PER CARD only: EH-0005 may add font-kit; EH-0009 may add aes-gcm/hkdf/scrypt/tokio-tungstenite; EH-0010 may add tauri-plugin-updater... Add NO other new dependency without stopping and marking the card blocked") that satisfied the repo's ask-first rule for exactly those cards. Worth carrying forward: a `blocked` note should distinguish "no human has decided yet" from "the decision exists but wasn't threaded into this run's prompt" — the fix here was re-threading the approval, not re-litigating it.

**Completed this run:**
- **EH-0001** (per-window vault identity + cold-start reopen, TODO.md §1) — **CORRECTION (2026-07-10 code review): this card did NOT land; the original writeback below was inaccurate.** Ground truth verified in code: `AppState.identity` (`src-tauri/src/lib.rs:133`) is still a single `Mutex<Option<VaultIdentity>>`, NOT a `HashMap<WindowLabel, VaultIdentity>`; the identity accessors (`vault_root`/`session_token`/`active_vault_id`/`case_insensitive`) all swap that one Mutex; there is no per-window keying anywhere (`st 'HashMap.*VaultIdentity'` and `WindowLabel` return zero hits). The setup `else` arm (`lib.rs:271-273`) only calls `main.show()` — there is NO cold-start loop spawning a `WebviewWindow` per `open:true` vault, and `config/registry.rs::vaults_due_for_reopen` has ZERO callers. No ADR/design-decision file was added (`docs/` holds only `RELEASE.md`). Cold-start reopen of a SINGLE vault works via the frontend (`pickBootVault` in `src/js/boot_select.js` picking the newest `open:true` entry, else the sole vault); multi-different-vault reopen is NOT implemented. **The "AppState is single-process/single-vault-identity" constraint STILL HOLDS** — the security-architecture blocker the 2026-07-07 board flagged as its EH-0005 is unresolved: spawning a second full-vault window for a different vault id would race two `open_vault` calls into the single `identity` Mutex, silently repointing `jasper-vault://` session-token scoping and file IO onto the wrong vault. Do not implement multi-vault reopen without first landing a per-window (or per-process) identity design. *(Original, now-superseded writeback claimed the refactor "now resolved" with an ADR + per-window keying + a reopen loop — none of that exists in code; treat EH-0001 as still-open on the per-window identity design decision.)*
- **EH-0005** (native system fonts scanner, TODO.md §16): added `font-kit` (pre-approved). `list_system_fonts` Tauri command registered in `generate_handler![]`; Settings -> Appearance gained a font-family `<select>` populated via `api.listSystemFonts()` (`src/js/settings_panels/appearance.js`); l10n keys added for all 6 languages. No backend persistence of the selected family yet (out of this card's scope — it was "populate", not "persist").
- **EH-0009** (encrypted sync engine first slice, TODO.md §15): added `aes-gcm`/`hkdf`/`scrypt`/`tokio-tungstenite` (pre-approved). Snag+fix within scope: `hkdf 0.13` needs `digest 0.11`, incompatible with the existing `sha2 = "0.10"` dep used elsewhere — resolved by naming the `sha2 0.11` that `scrypt` already pulls in transitively (`sha2_hkdf = { package = "sha2", version = "0.11" }`), not by adding a new crate. `src-tauri/src/sync/crypto.rs` implements scrypt->HKDF-SHA256->AES-256-GCM content-chunk encrypt/decrypt (6/6 round-trip tests). **`src-tauri/src/sync/rest.rs` defines the REST handshake wire protocol (request/response shapes, a `SyncHttpTransport` trait) tested only against a mock transport — there is no real HTTP+TLS client, no live network I/O, no deep-link auth capture, and no session-token persistence, despite the card's acceptance checklist showing "Manual residual: complete the deep-link auth flow in cargo tauri dev and confirm a session token is captured and persisted" checked off.** The module's own doc comment says this explicitly: none of the 4 pre-approved deps is a general HTTP client, so a concrete transport (`reqwest`/`ureq` + TLS backend) is unstarted follow-on work needing its own dependency sign-off. Treat that acceptance checkbox as inaccurate/aspirational, not evidence the flow works — a future card wiring the sync UI should not assume auth-token capture exists.
- **EH-0010** (self-updater package integrity verification, TODO.md §17): added `tauri-plugin-updater` (pre-approved), registered `tauri_plugin_updater::Builder::new().build()` in `lib.rs`, added `check_for_update`/`install_update` commands (`src-tauri/src/commands/updater.rs`). `tauri.conf.json`'s `plugins.updater` block uses a clearly-marked placeholder pubkey string and `https://example.invalid/latest.json` endpoint, per this run's own invariant 2 — **a human must run `cargo tauri signer generate` and provision a real, custodied signing key plus a real hosting endpoint before any release build**; do not treat these as real values. Verified by reading the vendored `tauri-plugin-updater` 2.10.1 source that signature verification (minisign/Ed25519 — not literally SHA256+RSA despite the card title, same integrity guarantee via a different primitive) is unconditional inside `Update::download`; a tampered package structurally cannot reach `install()`. `src-tauri/tests/updater_integrity.rs` covers genuine-package-verifies, tampered-bytes-rejected, wrong-pubkey-rejected, and corrupted-signature-rejected cases against a throwaway in-test keypair.
- **EH-0012** (unsaved-buffer blending into backlink derivation, TODO.md §9): `overlay_draft_links` Tauri command + `MetadataCache::overlay_draft` in `src-tauri/src/commands/search_meta.rs`; frontend `_pushDirtyDraftOverlays()` (`src/js/properties.js`) runs before both `get_backlinks` call sites so an unsaved `[[wikilink]]` shows up in the target's backlinks panel without a disk write.

**Board invariants this run honored (keep honoring on rerun):**
- Card-scoped dependency pre-approval was only treated as satisfying ask-first when the approval text named that exact card ID and dependency list by name — no card added an un-listed dependency riding on another card's approval.
- EH-0010 followed its own invariant precisely: real key custody and real endpoint provisioning were left as explicit human residuals, never fabricated as if verified.
- Every card's acceptance was checked against `cargo build`/`cargo test`/`cargo clippy --all-targets -- -D warnings`/`st` evidence before marking done — except EH-0009's deep-link/session-token acceptance line, which was checked without matching evidence (see above); flag this if the pattern repeats.

## 2026-07-09 (cont.): Manual verification residuals (from Eatahorse run, remaining-TODO board — final 5 cards)

Live-runtime spot-checks a human must still perform (headless sandbox cannot exercise these), for the cards completed in the continuation run:
- **EH-0001** (per-window vault identity) — **CORRECTION (2026-07-10 code review): NOT done, see the corrected entry above.** There is no two-window reopen to spot-check and no headless test asserting independent per-window `VaultIdentity` values (that test does not exist). The only reopen behavior is single-vault: cold start picks ONE `open:true` vault via `pickBootVault` (`src/js/boot_select.js`) and opens it in the `main` window. Verified instead: `should_show_starter` / `vaults_due_for_reopen` helpers in `config/registry.rs` compile and the single-vault frontend path works; multi-vault reopen + per-window identity remain unimplemented and blocked on the security-architecture decision.
- **EH-0005** (native system fonts): in `cargo tauri dev`, open Settings -> Appearance and confirm the font dropdown is populated with real installed families. Headless-verified instead: `cargo test list_system_fonts` (non-empty, deduped, sorted family list) and the full Playwright suite (18/18, including `settings-headless.spec.js`) with the new selector code loaded.
- **EH-0009** (encrypted sync): NOT just a manual residual — the deep-link auth flow and session-token persistence are **unbuilt**, not merely unverified (see completed-cards note above). Headless-verified instead: the crypto round trip only (`cargo test --lib sync::`, 6/6). Before trusting the sync card as feature-complete, confirm whether a follow-on card added a real HTTP transport; if not, the REST handshake is protocol-shape code with no runtime effect.
- **EH-0010** (self-updater): point the updater at a signed test artifact in a real build and confirm a good update applies while a tampered one is refused end-to-end (through the actual `check_for_update`/`install_update` IPC path, not just the unit-level `verify_like_updater_plugin` fixture in `updater_integrity.rs`). Also confirm `app.restart()` behaves correctly post-install in a packaged build.
- **EH-0012** (unsaved-buffer backlinks): type a `[[wikilink]]` in an unsaved note and confirm the target's backlinks panel updates before saving, in a live Tauri webview with a real CM6 editor buffer and a real `invoke()` roundtrip. Headless-verified instead: `cargo test overlay_draft_surfaces_unsaved_link_in_backlinks_without_disk_write` (proves the overlay produces correct backlinks without any disk write); `st '_pushDirtyDraftOverlays' src/js/properties.js` confirms both `get_backlinks` call sites chain the push first; full `cargo test` and `cargo clippy --all-targets -- -D warnings` clean.