# Jasper

Jasper is a note taking application similar to obsidian. It is a Tauri v2 desktop application built with a **Rust** backend and a **Vanilla HTML/CSS/JS** frontend.

For a more feature reach alternatives, check out: 

* https://lokusmd.com/
* https://helixnotes.com/

## Project Structure

- **`src/`**: The frontend code (HTML, CSS, JavaScript) that Tauri loads into the webview.
  - The text editor is built on CodeMirror and bundled to `src/vendor/cm-editor.bundle.js` using `esbuild`.
- **`src-tauri/`**: The Rust backend container, including Tauri builder, commands, configuration (`tauri.conf.json`), capabilities, and native icons.
- **`package.json`**: Node.js package definition for development tools, editor dependencies, and Playwright tests.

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
Rust tests verify system operations, file systems, security boundary escapes, and pure logic.
```bash
# Run all unit and integration tests
cargo test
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
  cargo fmt                       # Format code
  cargo clippy --all-targets -- -D warnings   # Run lints
  ```
* **Frontend**: Match existing indentation and coding styles in the HTML, CSS, and JS files.
