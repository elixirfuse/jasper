# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Primary: existing Obsidian vault owners and technical personal-knowledge-management (PKM) power users who maintain local Markdown vaults (including large vaults with thousands of notes, wikilinks, canvases, bases, and community plugins) and want an open-source, lightweight, fast, security-hardened desktop workspace without migrating or abandoning their vaults or plugin workflows.

## Product Purpose

Jasper is a local-first Markdown knowledge workspace built on Tauri v2 (a Rust backend and a plain HTML, CSS, and JavaScript frontend) that opens existing Obsidian vaults directly from disk with no import step and without writing to `.obsidian/`.

Success means power users can read, write, organize, search, and run compatible community plugins and themes in their existing vaults with fast cold startup, sub-second large-vault indexing, and explicit device-level security controls.

## Positioning

Open-source (MIT) native Rust/Tauri v2 desktop runtime paired with drop-in Obsidian vault, theme, and community plugin compatibility. Jasper isolates its own state in `.jasper/`, leaves `.obsidian/` untouched, indexes 10,000-note vaults in under a second, and enforces per-device hash-pinned plugin trust and a strict no-remote-origin CSP.

## Operating Context

- Local desktop folders on macOS, Windows, and Linux containing plain Markdown (`.md`), JSON Canvas (`.canvas`), Bases (`.base`), and attachments, often synced across devices by external tools (cloud folders, Git, Syncthing) or optional compile-gated cloud sync (`--features sync`).
- Core workflows:
  - Editing (CodeMirror 6 live preview, source mode, Vim keys) and reading view.
  - Wikilink navigation, backlinks, unlinked mentions, graph view, tags, full-text search, quick switcher, command palette, bookmarks, periodic notes, and templates.
  - Split panes, tabs, pop-out windows, and one window per vault.
  - CLI (`jasper`) and `jasper://` deep links, import/export (15+ sources, PDF print, static site publish), and Obsidian settings import.

## Capabilities and Constraints

- **Binding user commitment**: preserve drop-in Obsidian compatibility — vault file formats, Obsidian CSS variable and theme hooks (`src/styles/obsidian-compat.css`, `src/tests/obsidian-compat-css.spec.js`), and the Obsidian plugin API shim (`src/js/obsidian/`, `docs/PLUGIN-API.md`) — while never modifying `.obsidian/`.
- **Architecture & security boundaries**:
  - Tauri v2 with a Rust backend and zero-framework vanilla HTML/CSS/JS frontend (`src/`).
  - Per-window vault sessions; sanitized rendered Markdown and a strict CSP denying remote origins (`docs/SECURITY.md`).
  - Per-device hash-pinned plugin trust through a native dialog, plus explicit prompts for plugin network and local-address connections (`docs/PLUGIN_PERMISSIONS.md`).
  - Vault-scoped `fs` with no `child_process`, `net`, or unscoped filesystem access for plugins.
  - Optional cloud sync (private git repo or WebDAV) gated behind the `sync` Cargo feature (`docs/SYNC.md`).
- **Known documented gaps & release state**:
  - `v0.1.0` is currently a pre-release draft (build from source; no published binary release yet).
  - Bases support a subset of Obsidian filter syntax (`docs/VAULT.md`).
  - Community plugin compatibility is tracked against a 20-plugin headless corpus (`docs/PLUGIN.md`); Node/Electron-dependent plugins such as Obsidian Git are unsupported by design.

## Brand Commitments

- Product name: **Jasper**.
- License: MIT open source (`LICENSE`).
- Copy and terminology: concise, direct, and honest about compatibility scope and security boundaries — state measured caveats plainly rather than using marketing hype.

## Evidence on Hand

- Measured cold-start, indexing, and memory benchmarks on Apple M4 Max (`docs/BENCHMARKS.md`, summarized in `README.md`): ~420 ms boot / ~0.4 s index / ~42 + 63 MB for 1,000 notes; ~450 ms boot / ~0.9 s index / ~108 + 66 MB for 10,000 notes.
- Real app screenshots of an opened Obsidian vault (`docs/images/screenshot-editor.png`, `docs/images/screenshot-canvas.png`, `docs/images/screenshot-base.png`).
- Headless 20-plugin compatibility matrix (`docs/PLUGIN.md`) and Obsidian API parity record (`docs/PLUGIN-API.md`).
- Threat model, sanitizer, and permission documentation (`docs/SECURITY.md`, `docs/PLUGIN_PERMISSIONS.md`).
- **Absences not to fabricate**: no published customer testimonials, press quotes, user-count claims, pricing tiers, or published binary release links until `v0.1.0` ships.

## Product Principles

1. **Zero-lock-in Obsidian vault parity**: open existing vaults in place, keep notes as plain files, and never write to `.obsidian/`.
2. **API compatibility without compromising local safety**: support community themes and plugins through documented shims while keeping per-device trust, strict CSP, and vault-scoped permissions intact.
3. **Speed at scale**: keep boot, indexing, and memory linear and responsive on multi-thousand-note vaults.
4. **Earned familiarity for daily work**: prioritize predictable desktop knowledge-work ergonomics, keyboard-first navigation, and clear state feedback over novelty.

## Accessibility & Inclusion

- WCAG 2.2 AA contrast and target-size checks enforced in automated Playwright tests (`src/tests/design-system-headless.html`, `src/tests/ui-polish-headless.spec.js`).
- Keyboard navigation, ARIA labels on icon-only controls, `prefers-reduced-motion` (with in-app override), `prefers-contrast: more`, `forced-colors: active`, and RTL support.
- Localized across 16 languages (`src/js/translations/`, 100% key parity enforced by `settings-headless.spec.js` and `translation-coverage.spec.js`).
