## Purpose

- Jasper is a Tauri v2 desktop application built with a Rust backend and a Vanilla HTML/CSS/JS frontend.

### Best practices

- For searching codebase use `st` like you would ripgrep or `rg`. If index is stale run `st index` and then search.
- Try to keep code lines under 400. Split tests if it gets too long. Only split code/refactor if logical refactoring is needed.

## Commands

### Tauri & Rust Commands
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

### Frontend (`src`)
- The frontend is located in the `src` directory.
- Use semantic HTML5, modern vanilla CSS, and clean JavaScript.
- Avoid JS framework overhead unless explicitly asked.

### Code Style & Formatting
- Format Rust code with `cargo fmt`.
- Match existing indentation and coding styles in HTML, CSS, and JS files.

## Project Structure
- `src/`: Vanilla HTML, CSS, and JS frontend.
- `src-tauri/`: Rust backend, config, and Cargo setup.
  - `src-tauri/src/main.rs`: Main binary entrypoint.
  - `src-tauri/src/lib.rs`: Tauri builder and command handlers.
  - `src-tauri/tauri.conf.json`: Tauri configuration.
- `package.json`: Frontend package configuration, used for CodeMirror dependencies, esbuild bundling, and Playwright tests.
- `visual-reference/`: Visual assets or mockup references.

## Testing

Two-layer strategy: Rust for logic, Playwright for wired flows.

### Rust (logic layer)
- Use `cargo test` to run all Rust tests.
- Integration tests live in `src-tauri/tests/` and use `tempfile` for isolated, auto-cleaned vault fixtures.
- Shared fixture helper: `src-tauri/tests/fixtures.rs` — call `fixtures::build_vault()` to get a throwaway vault in any integration test.
- Unit tests (`#[cfg(test)]` blocks in `lib.rs`) cover pure helpers and error branches.
- Add new integration tests by creating `src-tauri/tests/<name>.rs` and importing `mod fixtures;`.

### Playwright (frontend flows)
- Run with `npx playwright test`.
- Tests live in `src/tests/` as `*.spec.js` files served against a static `python3 -m http.server` on port 8734.
- Each spec loads a paired `*-headless.html` page that stubs `window.__TAURI__.core.invoke` so tests run fully headless without the Tauri runtime.
- The stub sets `window.__TEST_RESULT__ = 'PASS' | 'FAIL'`; the spec asserts on that value.
- Covers wired flows: open-vault, render-tree, open-file, edit, save, watcher, error states, settings.
- Residual: the same flows against the real Tauri webview (live macOS build) are manual spot-checks only.

### What each layer owns
| Layer | Owns |
|---|---|
| Rust tests | FS ops (create/read/write/delete/rename), path-escape security, tree filtering, search/parse logic, error variants |
| Playwright | UI wiring: vault open -> tree render -> tab open -> edit -> save, watcher events, error display, settings persistence |
| Manual (macOS) | Real Tauri webview invoke path, native file-picker, OS-level watcher behavior |