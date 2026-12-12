# Jasper

Jasper is a note taking application similar to obsidian. It is a Tauri v2 desktop application built with a **Rust** backend and a **Vanilla HTML/CSS/JS** frontend.

For a more feature reach alternatives, check out: 

* https://lokusmd.com/
* https://helixnotes.com/

## Project Structure

- **`src/`**: The frontend code (HTML, CSS, JavaScript) that Tauri loads into the webview.
  - The text editor is built on CodeMirror 6 and bundled to [src/vendor/cm-editor.bundle.js](src/vendor/cm-editor.bundle.js) using `esbuild`.
  - The node-based Canvas system lives in [src/js/canvas/](src/js/canvas/) and [src/styles/canvas.css](src/styles/canvas.css) (see [docs/CANVAS.md](docs/CANVAS.md)).
- **`src-tauri/`**: The Rust backend container, including Tauri builder, per-window vault sessions, commands, configuration (`tauri.conf.json`), capabilities, and native icons.
- **`crates/`**: Shared Cargo workspace crates:
  - [`crates/jasper-core/`](crates/jasper-core/) — Pure-Rust vault I/O, security containment, scanner, link resolver, Live Preview parser, and workspace types.
  - [`crates/jasper-gpu/`](crates/jasper-gpu/) — Experimental GPUI desktop shell.
  - [`crates/jasper-import/`](crates/jasper-import/) & [`crates/jasper-import-ffi/`](crates/jasper-import-ffi/) — Multi-format vault importer crate and C FFI bridge.
  - [`crates/jasper-export/`](crates/jasper-export/) — Multi-format vault & note exporter crate (see [docs/EXPORT.md](docs/EXPORT.md)).
  - [`crates/jasper-ui/`](crates/jasper-ui/) — Shared fuzzy matching and CSS security helpers.
- **`docs/`**: Architecture, compatibility, security, and developer documentation.
- **`design-system/`**: Token and component design specifications ([design-system/DESIGN.md](design-system/DESIGN.md)).
- **`package.json`**: Node.js package definition for development tools, editor/postprocessor bundles, and Playwright tests.

---

## Getting Started

### Prerequisites

- **Rust**: Install via [rustup](https://rustup.rs/)
- **Node.js**: Install Node.js (for frontend dependencies, bundler, and tests)
- **Tauri CLI**: Install with `cargo install tauri-cli` (or run via `cargo tauri`)

### Setup

1. **Install Node.js dependencies**:
   ```bash
   npm install
   ```

2. **Bundle the CodeMirror editor**:
   ```bash
   npm run build:editor
   ```

---

## Development Commands

### Running the App

To start the Tauri application in development mode with hot-reloading:
```bash
cargo tauri dev
```

### Building the Release Bundle

To compile and bundle the production release of the application:
```bash
cargo tauri build
```

---

## Testing

Jasper uses a two-layer testing strategy:

### 1. Backend & Logic (Rust)
Rust tests verify system operations, file systems, security boundary escapes, importers/exporters, and pure logic.
```bash
# Run all workspace unit and integration tests
cargo test --workspace --all-targets
```

### 2. Frontend & Flow Wiring (Playwright)
Playwright tests verify user flows (such as opening vaults, editing files, rendering trees, and settings persistence) fully headlessly using custom HTML pages that mock the Tauri backend `window.__TAURI__.core.invoke` calls.
```bash
# Run tests headlessly
npm run test

# Run tests in headed mode
npm run test:headed
```

---

## Code Quality & Formatting

* **Rust Backend**:
  ```bash
  cargo fmt --all                                  # Format code
  cargo clippy --workspace --all-targets -- -D warnings   # Run lints
  ```
* **Frontend**: Match existing indentation and coding styles in the HTML, CSS, and JS files.

---

## Documentation

| Document | Topic |
|---|---|
| [docs/CANVAS.md](docs/CANVAS.md) | Node-based Canvas architecture (DOM + SVG scene, embeds, Bezier edges, culling, Rust indexing) |
| [docs/LIVEPREVIEW.md](docs/LIVEPREVIEW.md) | Rust-backed CodeMirror 6 Live Preview parser & decorations |
| [docs/EXPORT.md](docs/EXPORT.md) | `jasper-export` multi-format export engine & single-note PDF print |
| [docs/PUBLISH.md](docs/PUBLISH.md) | Jasper Publish static site generator & local loopback preview |
| [docs/NOTE_COMPOSER.md](docs/NOTE_COMPOSER.md) | Note Composer, Unique Note, Random Note, and Web Viewer core plugins |
| [docs/PERIODIC_NOTES.md](docs/PERIODIC_NOTES.md) | Daily, Weekly, Monthly, and Quarterly periodic notes & calendar sidebar |
| [docs/SLASH_COMMANDS.md](docs/SLASH_COMMANDS.md) | Editor `/` Slash Commands core plugin |
| [docs/PLUGIN.md](docs/PLUGIN.md) & [docs/PLUGIN-API.md](docs/PLUGIN-API.md) | Obsidian-compatible plugin system, trust model, and API reference |
| [docs/THEME.md](docs/THEME.md) | CSS variable layers, built-in themes, and community themes |
| [docs/VAULT.md](docs/VAULT.md) | Vault layout, `.jasper/` config schema, and Obsidian compatibility |
| [docs/SECURITY.md](docs/SECURITY.md) | Trust boundaries, sanitizers, `jasper-vault://`, CSP, and accepted risks |
| [docs/RELEASE.md](docs/RELEASE.md) | Release signing, minisign updater, and `latest.json` |
