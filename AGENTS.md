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
- rust-analyzer "unlinked file" / dead-code diagnostics go STALE after adding a `mod` declaration or a new file — the IDE panel lags the module tree. Trust `cargo clippy --all-targets -- -D warnings` / `cargo build`, not the diagnostics panel, before acting on a "not included in module tree" or "never used" warning.

### Frontend (`src`)
- The frontend is located in the `src` directory.
- Use semantic HTML5, modern vanilla CSS, and clean JavaScript.
- Avoid JS framework overhead unless explicitly asked.
- **Centralized Localization (L10n)**:
  - Do not hardcode user-facing strings in HTML or JavaScript.
  - Register all new strings/keys in the `TRANSLATIONS` map inside `js/l10n.js`.
  - When adding strings, they **must** be translated to all supported major languages: English (`en`), Spanish (`es`), Chinese (`zh`), French (`fr`), German (`de`), and Japanese (`ja`). Stick with these big/major languages first.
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