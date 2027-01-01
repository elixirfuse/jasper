<div align="center">

<img src="src-tauri/icons/128x128@2x.png" alt="Jasper logo" width="112" />

# Jasper

A local-first Markdown notes app that opens Obsidian vaults as they are and runs Obsidian community plugins.<br/>
Built with Tauri v2: a Rust backend and a plain HTML, CSS and JavaScript frontend, no framework.

[![CI](https://github.com/elixirfuse/jasper/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/elixirfuse/jasper/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)
![Tauri](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-backend-B7410E?logo=rust&logoColor=white)

[Features](#features) • [Screenshots](#screenshots) • [Install](#install) • [Obsidian compatibility](#obsidian-compatibility) • [Performance](#performance) • [Development](#development) • [Docs](#documentation) • [License](#license)

</div>

- **Your notes stay plain files.** A vault is a folder of Markdown, canvases and bases on your disk. Jasper keeps its own settings in `.jasper/` and never writes to `.obsidian/`.
- **Fast on large vaults.** A 10,000-note vault is fully indexed in under a second, and the window shows a 1,000-note vault in about 0.4 s ([numbers and caveats](#performance)).

## Screenshots

![Editing a daily note with tasks, tags and the backlinks panel](docs/images/screenshot-editor.png)

<p>
  <img src="docs/images/screenshot-canvas.png" alt="A JSON Canvas board with text cards, an embedded note, a group and labeled edges" width="49%" />
  <img src="docs/images/screenshot-base.png" alt="A base showing books from the Reading folder as a table of their properties" width="49%" />
</p>

All three show an Obsidian vault (it has a `.obsidian/` folder) opened as-is, with no import step.

## Features

**Writing**
- CodeMirror 6 editor with live preview, a source mode and Vim keys, plus a separate reading view.
- Wikilinks with aliases and headings, embeds, callouts, tasks, tables, footnotes and frontmatter properties.
- Math (MathJax), syntax highlighting and inline PDF embeds.
- Slash commands, templates, daily, weekly, monthly and quarterly notes.

**Organizing**
- Backlinks and unlinked mentions, including links you have typed but not saved yet.
- Graph view, tags, full-text search, bookmarks and a quick switcher.
- Canvas (JSON Canvas, the same `.canvas` format as Obsidian) and Bases (`.base` table views over note properties).
- Renaming a note or folder rewrites every link to it, in notes and canvases.

**Workspace**
- Split panes, tabs, pop-out windows, and one window per vault.
- Four built-in themes (Jasper, Slate, Obsidian, shadcn) in light and dark, plus Obsidian community themes and CSS snippets.
- Rebindable hotkeys, a command palette, and the interface in 16 languages.

**Moving notes in and out**
- Import from Apple Notes, Apple Journal, Bear, Evernote, Google Keep, Logseq, Notion (export or API), OneNote (local export), Roam, Samsung Notes, Tomboy, Airtable, CSV, HTML, TextBundle and Markdown folders.
- Export to Markdown (folder or zip), HTML, JSON, CSV, Evernote, TextBundle or a full vault zip; print a single note to PDF.
- Publish a vault as a static website, with a local preview.
- A `jasper` command line with an interactive mode, and `jasper://` links.

**Security**
- Community plugins run only after you trust them on this device, pinned to the exact `main.js` you reviewed. A synced vault cannot turn a plugin on by itself.
- Rendered notes are sanitized, remote content is blocked by the content security policy, and camera, microphone and location are denied to every page. Details in [docs/SECURITY.md](docs/SECURITY.md).

Cloud sync to a private git repository or a WebDAV share exists but is off in default builds (`cargo build --features sync`, see [docs/SYNC.md](docs/SYNC.md)).

## Install

Download Jasper for macOS (Apple Silicon and Intel), Windows or Linux from the [releases page](https://github.com/elixirfuse/jasper/releases/latest). On macOS you can also install it from the [Elixirfuse Homebrew tap](https://github.com/elixirfuse/homebrew-tap):

```bash
brew install --cask elixirfuse/tap/jasper
```

**First launch on macOS.** Jasper is not notarized by Apple yet, so macOS blocks it the first time, whether it came from Homebrew or from a `.dmg` on the [releases page](https://github.com/elixirfuse/jasper/releases). Move `jasper.app` to Applications, then remove the download flag:

```bash
xattr -dr com.apple.quarantine /Applications/jasper.app
```

This skips Apple's check for this one app, so only do it for a copy you got from one of those two places. You may need to do it again after reinstalling or upgrading. Without Terminal: try to open Jasper once, then choose **Open Anyway** in System Settings > Privacy & Security.

**Make Jasper the default app.** Settings > General > Default app shows what opens your `.md`, `.canvas` and `.base` files and has a button to switch them to Jasper. macOS may ask you to confirm each type. Windows lets only you change defaults, so the button opens the right Settings page. On Linux it covers Markdown only, and needs an installed package (not a bare AppImage).

### Build from source

**Prerequisites:** [Rust](https://rustup.rs/), [Node.js](https://nodejs.org/) and the Tauri CLI (`cargo install tauri-cli`). Linux also needs the [Tauri system packages](https://v2.tauri.app/start/prerequisites/).

```bash
git clone https://github.com/elixirfuse/jasper.git
cd jasper
npm install
npm run build:editor
cd src-tauri
cargo tauri build --no-sign
```

The bundle lands in `target/release/bundle/`. `--no-sign` is needed because updates are signed with a key only the release workflow has. To run it in development mode instead, use `cargo tauri dev` from `src-tauri/`.

## Obsidian compatibility

**Vaults.** Point Jasper at an existing Obsidian vault folder and it opens as-is: notes, links, attachments, canvases and bases are the same files. Your `.obsidian/` folder is left untouched.

- **Settings import:** Settings > General > Import Obsidian settings copies settings, hotkeys, core plugin toggles and property types from `.obsidian/`, after a confirmation that lists what it will overwrite. Community plugins, themes and snippets are never imported.
- **Known gaps:** Bases support only `file.name`, `file.path`, `file.ext` and `file.folder`, block-style YAML, and comparison, `contains`, `matches` and `isEmpty` filters. Filter functions such as `file.inFolder()` are rejected, so a base written in Obsidian may need its filters rewritten. The workspace layout is not imported. Field-by-field details are in [docs/VAULT.md](docs/VAULT.md).

**Plugins and the UI API.** Jasper implements Obsidian's plugin API on its own shims, and plugins can be installed from Obsidian's community catalog. Covered:

- the `Plugin` lifecycle, vault and file manager, and a synchronous metadata cache
- the workspace with leaves, views and events
- modals, menus, settings tabs and Markdown post-processors
- the Lucide icon set, and CodeMirror 6 editor extensions that share the editor's own modules

The 25 most downloaded community plugins, tested on 2026-12-23 in a real macOS build with all of them enabled at once. 23 of 25 load:

| Result | Plugins |
|---|---|
| Work: main feature used in the app (19) | Excalidraw, Templater, Dataview, Tasks, Advanced Tables, Calendar, TaskNotes, Style Settings, Kanban, QuickAdd, Editing Toolbar, Iconize, Omnisearch, Minimal Theme Settings, Outliner, Homepage, Linter, Notebook Navigator, Recent Files |
| Partly work (2) | Git (commits work; no password prompt, push and pull not tested), Smart Connections (since 2026-12-24 its related notes and graph work, with the default English model; its other local models are not included) |
| Load, main feature not tested (2) | Copilot (needs a provider key), Remotely Save (needs a remote) |
| Do not load (2) | Claudian (needs raw network sockets), Importer (use Jasper's own import) |

"Work" means the main feature did its job, not that every option was tried.

Plugins get a vault-scoped `fs`. Starting a program such as `git` asks you first in a native dialog, and Electron and raw sockets (`net`) are refused. Versions, what was tried for each plugin, and the API comparison are in [docs/PLUGIN.md](docs/PLUGIN.md) and [docs/PLUGIN-API.md](docs/PLUGIN-API.md).

## Performance

Measured on an Apple M4 Max with a release build, cold start, median of 3 runs:

| Vault | Boot done | Link index ready | Memory (app + page) |
|---|---|---|---|
| 1,000 notes | about 420 ms | about 0.4 s | about 42 + 63 MB |
| 10,000 notes | about 450 ms | about 0.9 s | about 108 + 66 MB |

Recent work behind these numbers: link indexing went from quadratic to linear (a 10,000-note vault used to never finish), closed editors no longer leak, and the plugin metadata snapshot (about 30 MB at 10,000 notes) is only loaded when a plugin needs it.

What these numbers do not cover:

- One machine only.
- Boot is timed from when the app's own code starts, not from the click.
- Plugins add their own cost: 11 popular plugins added about 370 ms and roughly 100 MB of page memory.
- The first index after a reboot took about twice as long, before the OS had the files cached.

The timeline, methods and raw tables are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Development

```bash
npm install
npm run build:editor          # bundle the CodeMirror editor
cd src-tauri && cargo tauri dev
```

Tests come in two layers: Rust for logic (file operations, path containment, parsing, import and export) and Playwright for UI wiring against stubbed backends.

```bash
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
npm run test                  # Playwright, headless
```

**Layout:**

- `src/`: the frontend Tauri loads into the webview.
- `src-tauri/`: the Rust backend (commands, per-window vault sessions, configuration).
- `crates/`: shared crates: `jasper-core` (vault I/O, containment, link resolver, live-preview parser), `jasper-import`, `jasper-export`, `jasper-ui` and the experimental `jasper-gpu` shell.

Contributor rules live in [AGENTS.md](AGENTS.md).

## Documentation

| Document | Topic |
|---|---|
| [docs/VAULT.md](docs/VAULT.md) | Vault layout, `.jasper/` config, Obsidian compatibility and settings import |
| [docs/PLUGIN.md](docs/PLUGIN.md) and [docs/PLUGIN-API.md](docs/PLUGIN-API.md) | Plugin system, trust model, compatibility corpus and API reference |
| [docs/PLUGIN_PERMISSIONS.md](docs/PLUGIN_PERMISSIONS.md) | What plugins may do, how approval works, and the Node.js and `child_process` limits |
| [docs/BENCHMARKS.md](docs/BENCHMARKS.md) | Startup timeline, memory and leak measurements |
| [docs/SECURITY.md](docs/SECURITY.md) | Trust boundaries, sanitizers, `jasper-vault://`, CSP and accepted risks |
| [docs/CANVAS.md](docs/CANVAS.md) | Canvas renderer, embeds, edges and indexing |
| [docs/LIVEPREVIEW.md](docs/LIVEPREVIEW.md) | Rust-backed live preview parser and decorations |
| [docs/THEME.md](docs/THEME.md) | CSS variable layers, built-in and community themes |
| [docs/EXPORT.md](docs/EXPORT.md) | Export formats and single-note PDF |
| [docs/PUBLISH.md](docs/PUBLISH.md) | Static site publishing and local preview |
| [docs/PERIODIC_NOTES.md](docs/PERIODIC_NOTES.md) | Daily, weekly, monthly and quarterly notes |
| [docs/SLASH_COMMANDS.md](docs/SLASH_COMMANDS.md) | Editor slash commands |
| [docs/NOTE_COMPOSER.md](docs/NOTE_COMPOSER.md) | Note Composer, Unique Note, Random Note and Web Viewer |
| [docs/SYNC.md](docs/SYNC.md) | Optional cloud sync over git or WebDAV |
| [docs/RELEASE.md](docs/RELEASE.md) | Release signing, updater and `latest.json` |

## Alternatives

If you want something more feature-complete today, look at [Lokus](https://lokusmd.com/) or [HelixNotes](https://helixnotes.com/).

## License

MIT, see [LICENSE](LICENSE).
