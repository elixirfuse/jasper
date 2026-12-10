# Jasper Live Preview

Jasper's **Live Preview** is a hybrid editing mode for CodeMirror 6 (`cm-editor.bundle.js`) backed by a pure-Rust Obsidian-dialect Markdown parser (`jasper-core`). It renders headings, inline formatting, links, callouts, GFM tables, math, Mermaid diagrams, task checkboxes, code blocks, and embeds inline while keeping the underlying plain-text Markdown directly editable—revealing raw syntax whenever the cursor or selection enters a span or block.

---

## Architecture & How It Works

Live Preview runs as a two-layer pipeline that pairs **0 ms local interactivity** with **authoritative Rust parsing and vault resolution**:

```text
Keystroke / Selection
   │
   ├─► 0 ms synchronous fallback (fallback-parser.js)
   │      └─► livePreviewDocField (StateField, bumped `version`)
   │             ├──► livePreviewBlockField (StateField)  ──► block: true replace/widget decos
   │             └──► livePreviewInlinePlugin (ViewPlugin)──► visibleRanges marks, hides, atomicRanges
   │
   └─► 24 ms debounced Rust IPC (rustLivePreviewSyncPlugin)
          └─► Tauri command `parse_live_preview(content, sourceRel)`
                 ├──► jasper_core::live_preview::parse_document(&content)   [UTF-16 offsets]
                 ├──► metadata::resolve_target(...)                         [batched link status]
                 └──► resource_prefix (`jasper-vault://<token>/`)
                        └─► dispatches `setRustLivePreviewEffect` (if `version` still matches)
```

### 1. Pure-Rust Parser (`crates/jasper-core/src/live_preview/`)
- **Linear-time & bounded**: Single-pass line state machine for blocks (`blocks.rs`) followed by a bounded linear inline scanner (`inlines.rs`) over non-excluded spans, under `#![forbid(unsafe_code)]`.
- **Hard safety caps**: `MAX_DOC_BYTES = 10 MiB`, `MAX_DOC_LINES = 250,000`, `MAX_INLINE_STEPS = 2,000,000` prevent stack overflows or quadratic delimiter backtracking on untrusted synced vault files.
- **Exact UTF-16 Offsets (`Utf16Mapper`)**: Precomputes UTF-8 byte → UTF-16 code-unit mappings in one linear pass (with an `O(1)` ASCII fast path). Because CodeMirror 6 indexes documents in UTF-16 code units, emojis (such as `==🔴 highlight==`) and CJK characters stay 1:1 aligned across Rust and JS without off-by-one shifts.

### 2. Two-Tier CodeMirror 6 Rendering (`src/js/editor/live-preview/`)
CodeMirror 6 forbids `block: true` decorations from `ViewPlugin`s and forbids overlapping `Decoration.replace` ranges. Jasper splits decorations strictly across two primitives:
- **`livePreviewBlockField` (`StateField`)**: Owns all `block: true` decorations—YAML frontmatter fold chip, horizontal rules, callouts, GFM tables, Mermaid diagrams, display math (`$$...$$`, replacing when unfocused and appending a live-rendered preview widget below the block when focused), and standalone single-line image/note embeds. Tracks `replacedSpans` so inline decorations never overlap a block-replaced region.
- **`livePreviewInlinePlugin` (`ViewPlugin`)**: Computes viewport-scoped (`view.visibleRanges`) line classes, inline marks, hidden delimiter `Decoration.replace({})` ranges, inline widgets (task checkboxes, bullets, quote borders, external link icons, highlight color swatches, code block copy/language flair, inline math, inline images), and `EditorView.atomicRanges` so cursor motion skips cleanly over hidden syntax.
- **`interactionStatePlugin` (`ViewPlugin`)**: Suspends decoration rebuilds while `view.composing` (IME) or `mouseDown` (mouse drag selection) is active, mapping existing decorations via `tr.changes` until the interaction completes—preventing mid-drag layout jumps.
- **`editorFocusField` (`StateField`)**: Tracks editor focus (`focus`/`blur` DOM handlers) so unfocused editors stay cleanly rendered and focused editors reveal raw syntax only on the active line/span.

### 3. Synchronous Fallback + Rust Reconciliation
- Typing updates `livePreviewDocField` immediately via `fallback-parser.js` (keeping the previous `resolvedLinks` / `resourcePrefix` cache so resolved links do not flash unresolved mid-keystroke) and increments `version`.
- `rustLivePreviewSyncPlugin` debounces `parse_live_preview` by `24 ms` (and runs immediately on mount). When the IPC response returns, `setRustLivePreviewEffect` is applied only if `effect.version === state.version`, guaranteeing stale Rust results never overwrite newer edits.
- Headless Playwright fixtures without a Tauri runtime run directly on `fallback-parser.js` with zero IPC stubs required.

---

## Comparison with Obsidian

| Feature | Obsidian Live Preview | Jasper Live Preview |
| --- | --- | --- |
| **Editing modes** | Reading / Live Preview / Source | Reading / Live Preview (`live_preview`) / Source (`source`) via `modeCompartment` |
| **Headings (`#`–`######`)** | Styled H1–H6; hides `# ` off-line; preserves bare `# ` | Same (`cm-lp-h1`–`cm-lp-h6`; preserves empty `# ` when `marker_to == to`) |
| **Inline formatting** | `**bold**`, `*italic*`, `***both***`, `~~strike~~`, `` `code` ``, `==highlight==`, `%%comment%%`, `\escape` | Same + consumed-closer guard preventing adjacent `**a**, **b**` cross-matching |
| **6-Color Highlights** | `==🔴 …==` etc. + clickable swatch widget on reveal | Same (`red`, `orange`, `yellow`, `green`, `blue`, `purple` + `HighlightColorSwatchWidget` cycle) |
| **Lists & Tasks** | Bullet dots, ordered numbers, clickable `[ ]`/`[x]` checkboxes | Same (`BulletWidget`, `CheckboxWidget` dispatching in-place toggle without moving caret) |
| **Blockquotes & Callouts** | Left border bars; `> [!type]+/-` callout cards with fold & rich body | Same + Reading-View parity body via `render_markdown_fragment` (`pulldown-cmark` + `ammonia` + `DOMPurify`) |
| **GFM Tables** | Rendered table widget; clicking a cell focuses editor inside cell | Same, using Rust-computed per-cell UTF-16 `from..to` offsets for exact caret placement |
| **Fenced Code Blocks** | Styled block with language/copy flair; hides fences when unfocused | Same + Lezer nested syntax highlighting (`js`, `ts`, `css`, `html`, `svg`, etc.) |
| **Mermaid Diagrams** | Rendered SVG widget for ` ```mermaid ` fences | Lazy-loaded `pele.min.js` + `DOMPurify` SVG profile (`links: false`, `images: false`) |
| **Math (`$` / `$$`)** | Inline & block MathJax; preview below active `$$` block | Same via lazy-loaded `mathjax.min.js` + macro lockdown (`\href`/`\style`/`\class`/`\cssId`/`\data`) |
| **Wikilinks & Embeds** | `[[target\|alias]]`, unresolved dimming, `![[img\|WxH]]`, `#invert`, `![[Note]]` | Same + single-IPC batched vault resolution + `jasper-vault://` media URLs + lightbox zoom |
| **Tags & Footnotes** | Clickable `#tag` pills, `[^1]` superscript refs, `[^1]:` defs | Same (`onTagClick` opens vault search `tag:#...`) |
| **YAML Frontmatter** | Properties UI / folded YAML | Collapses to `YAML` chip (`FrontmatterFoldWidget`) when unfocused; click reveals raw YAML |

### Architectural Advantages Over Electron/JS-Only Implementations
1. **Rust-backed full-document AST & batched link resolution**: A single `parse_live_preview` call parses the entire document in native Rust and resolves every wikilink/embed against the vault in one pass, avoiding per-link JS metadata cache lookups.
2. **Reading-View HTML/XSS Parity**: Callout bodies and note embeds reuse Jasper's Rust `parse::render` (`pulldown-cmark` + `inline.rs` + `ammonia`) plus frontend `DOMPurify`, eliminating rendering drift and raw-HTML injection vectors.
3. **Exact per-cell UTF-16 table offsets**: Clicking any rendered table header or cell places the CM6 cursor directly at the start of that cell's Markdown span.
4. **Zero-dependency headless testability**: The 1:1 JS fallback parser keeps the full CM6 Live Preview testable in Playwright without Tauri.

---

## Files & Module Map

### Rust Backend
| File | Role |
| --- | --- |
| [crates/jasper-core/src/lib.rs](../crates/jasper-core/src/lib.rs) | Exposes `pub mod live_preview` (`#![forbid(unsafe_code)]`, Tauri-free) |
| [crates/jasper-core/src/live_preview/mod.rs](../crates/jasper-core/src/live_preview/mod.rs) | `LivePreviewDoc`, `Span16`, `LpBlock`, `LpInline`, `Utf16Mapper`, `parse_document()` |
| [crates/jasper-core/src/live_preview/blocks.rs](../crates/jasper-core/src/live_preview/blocks.rs) | Linear block parser (frontmatter, fences, `$$` math, headings, HRs, callouts, quotes, GFM tables, lists/tasks, footnotes) |
| [crates/jasper-core/src/live_preview/inlines.rs](../crates/jasper-core/src/live_preview/inlines.rs) | Bounded linear inline scanner (emphasis, 6-color highlights, code, comments, escapes, wikilinks, MD links, bare URLs, tags, math, footnotes) |
| [crates/jasper-core/src/live_preview/tests.rs](../crates/jasper-core/src/live_preview/tests.rs) | Unit tests for blocks, UTF-16 emoji/CJK offsets, table cells, adjacent delimiters, and hostile inputs |
| [src-tauri/src/commands/search_meta.rs](../src-tauri/src/commands/search_meta.rs) | `parse_live_preview` and `render_markdown_fragment` Tauri commands + command tests |
| [src-tauri/src/lifecycle.rs](../src-tauri/src/lifecycle.rs) | Registers `parse_live_preview` and `render_markdown_fragment` in `generate_handler![]` |

### Frontend & Editor Bundle
| File | Role |
| --- | --- |
| [src/js/api/api_io.js](../src/js/api/api_io.js) | `api.parseLivePreview(content, sourceRel)` and `api.renderMarkdownFragment(markdown)` IPC wrappers |
| [src/js/editor/live-preview/index.js](../src/js/editor/live-preview/index.js) | `livePreviewExtension(opts)` assembly, focus/blur handlers, link/tag click routing (`Alt+click` edits, `Cmd/Ctrl+click` always opens) |
| [src/js/editor/live-preview/state.js](../src/js/editor/live-preview/state.js) | `livePreviewDocField`, `editorFocusField`, `interactionStatePlugin`, selection & URL/HTML sanitization helpers |
| [src/js/editor/live-preview/decorations.js](../src/js/editor/live-preview/decorations.js) | `livePreviewBlockField`, `livePreviewInlinePlugin`, `atomicRanges`, and `rustLivePreviewSyncPlugin` |
| [src/js/editor/live-preview/widgets_inline.js](../src/js/editor/live-preview/widgets_inline.js) | `CheckboxWidget`, `BulletWidget`, `QuoteBorderWidget`, `ExternalLinkIconWidget`, `HighlightColorSwatchWidget`, `CodeBlockFlairWidget`, `MathWidget` |
| [src/js/editor/live-preview/widgets_blocks.js](../src/js/editor/live-preview/widgets_blocks.js) | `FrontmatterFoldWidget`, `HrWidget`, `MermaidBlockWidget`, `CalloutBlockWidget`, `TableBlockWidget`, `ImageEmbedWidget`, `NoteEmbedWidget` |
| [src/js/editor/live-preview/fallback-parser.js](../src/js/editor/live-preview/fallback-parser.js) | Synchronous JS mirror of the Rust parser for 0 ms keystrokes & headless tests |
| [src/js/editor/cm-editor.js](../src/js/editor/cm-editor.js) | Connects `livePreviewExtension` into `modeCompartment`, updates `wikilinkAt()` for rendered links |
| [src/js/editor/editor_ui.js](../src/js/editor/editor_ui.js) | Seeds initial `mode` (`live`/`source`) and wires `onTagClick`, `onExternalLinkClick`, `parseLivePreview`, `renderMarkdownFragment` |
| [src/js/ui/actions_extra.js](../src/js/ui/actions_extra.js) | Toggles `.is-source-mode` and `.is-live-preview` on `.editor-content` and reconfigures CM6 |
| [src/js/ui/image_lightbox.js](../src/js/ui/image_lightbox.js) | Opens image lightbox when clicking `.cm-lp-image-embed img` |
| [src/styles/live_preview.css](../src/styles/live_preview.css) | Theme-token-backed styles for headings, highlights, callouts, tables, code blocks, embeds, RTL |
| [src/index.html](../src/index.html) | Loads `styles/live_preview.css` |
| [src/vendor/cm-editor.bundle.js](../src/vendor/cm-editor.bundle.js) | Tracked IIFE bundle built by `npm run build:editor` |
| [src/tests/live-preview-headless.html](../src/tests/live-preview-headless.html) & [.spec.js](../src/tests/live-preview-headless.spec.js) | Playwright acceptance suite against the real `cm-editor.bundle.js` |

---

## IPC Contract

### `parse_live_preview(content: String, source_rel: Option<String>) -> LivePreviewResponse`
- Rejects payloads `> 10 MiB`.
- Returns:
  ```json
  {
    "doc": { "frontmatter": { "from": 0, "to": 24 }, "blocks": [...], "inlines": [...] },
    "resolved_links": { "Target": "Notes/Target.md", "Missing": null },
    "resource_prefix": "jasper-vault://<session-token>/"
  }
  ```
- When no vault is open, still parses `doc` cleanly with `resolved_links: {}` and `resource_prefix: null`.

### `render_markdown_fragment(markdown: String) -> String`
- Rejects fragments `> 1 MiB`.
- Resolves wikilinks against current vault files and runs `parse::render` (`pulldown-cmark` + `inline.rs` + `ammonia`). Frontend callers also pass the result through `_sanitizeHtml` (`DOMPurify`) before DOM insertion.

---

## Developer Guide

### Non-Negotiable Invariants
1. **UTF-16 offsets everywhere**: Rust spans must pass through `Utf16Mapper::map` before serialization. Never return raw UTF-8 byte offsets to CodeMirror 6.
2. **No `block: true` in `ViewPlugin`**: All block replacements/widgets must originate in `livePreviewBlockField` (`StateField`).
3. **No overlapping `Decoration.replace`**: `buildInlineDecorations` skips spans overlapping `replacedSpans` and sorts/filters inline replaces by `r.from < lastEnd`.
4. **Always use `.field(..., false)` in `update` hooks**: Compartment reconfiguration (`live` ↔ `source`) removes Live Preview `StateField`s on the fly; passing `false` prevents `RangeError: Field is not present in this state`.
5. **Security & sanitization**: Validate link URLs with `isSafeUrl()`, never inject unsanitized HTML (`sanitizeFragmentHtml`), and destroy Pele handles in widget `destroy()`.
6. **Rebuild the bundle**: After editing any file under `src/js/editor/`, always run `npm run build:editor` so `src/vendor/cm-editor.bundle.js` stays in sync.

### Adding a New Construct
1. Add the variant to `LpBlock` or `LpInline` in `crates/jasper-core/src/live_preview/mod.rs` and parse it in `blocks.rs` or `inlines.rs` using `Utf16Mapper`.
2. Mirror the exact JSON shape in `src/js/editor/live-preview/fallback-parser.js`.
3. Add the decoration/widget in `decorations.js` (plus `widgets_blocks.js` or `widgets_inline.js`) and styles in `src/styles/live_preview.css`.
4. Add unit tests in `crates/jasper-core/src/live_preview/tests.rs` and browser assertions in `src/tests/live-preview-headless.spec.js`.

### Verification Commands
```bash
# Rust formatting, lints, and tests (from repo root)
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets

# Rebuild CM6 bundle and run Playwright headless tests
npm run build:editor
npm run test
```
