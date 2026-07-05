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
- `workspace.rs` (`WorkspaceState`/`SidebarState`) is dual-serialized: the same `.jasper/workspace.json` is read/written by BOTH Rust (`workspace.rs`) and JS (`src/js/workspace.js`: `createInitialWorkspace`/`createEmptyWorkspace`/`serializeWorkspace`/`deserializeWorkspace`). A schema change must land on both sides AND both test layers (`workspace.rs` `#[cfg(test)]` + `src/tests/workspace-headless.html`); missing-key defaults must match across them.
- `#[serde(default)]` fills a missing field with the *type's* `Default`, not intent. When a new field's "absent key" value should differ from its siblings' default (e.g. a dock that ships collapsed while others ship open), use a field-specific `#[serde(default = "fn")]` — a bare `#[serde(default)]` silently gives the wrong value to existing configs on upgrade.

### Frontend (`src`)
- The frontend is located in the `src` directory.
- Use semantic HTML5, modern vanilla CSS, and clean JavaScript.
- Avoid JS framework overhead unless explicitly asked.
- `src/index.html` loads all JS as plain `<script>` tags (no `type="module"`) sharing one global scope. Order is load-bearing: a script may call a global an earlier tag defines. When splitting a file, do not copy-paste a shared helper into multiple new files — one gets silently shadowed by another with no error. Check `src/index.html`'s script-order comment block before adding/reordering tags.
- `src/vendor/*.js` (e.g. `cm-editor.bundle.js`, `purify.min.js`) must be tracked in git. `cm-editor.bundle.js` is generated via `npm run build:editor`; other vendor files (e.g. `purify.min.js`) are manually vendored with no build step — if referenced from `index.html`, confirm with `git status` that they're committed, not just present on disk.
- Any per-leaf view state (canvas refs, rAF handles, listener controllers, camera/viewport) must be keyed by `leafId` in a `Map`, mirroring `editor_ui.js`'s `editorHandles` — the workspace supports split panes, so bare module-scope `let`s for "the active view" silently collide/tear down another leaf's state the moment two leaves show that view type at once.
- Sidebar `.collapsed { width: 0 }` needs `!important`: `resize.js` writes an inline `style.width` on drag that otherwise outranks the class rule, leaving a resized panel un-collapsible by its toggle.
- `:has()` is available in the Tauri webview (WKWebView ≥15.4 macOS / WebView2 Chromium Windows) — safe for structural CSS (e.g. hiding a handle when its sibling panel is `.collapsed`).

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
  - `src-tauri/src/fsio.rs`: Vault filesystem operations (read/write/create/rename/delete).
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