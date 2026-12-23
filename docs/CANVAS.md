# Jasper Node-Based Canvas System

Jasper's **Canvas** (`.canvas`) is an Obsidian-parity visual node-and-edge board implementing the **JSON Canvas 1.0** specification. Rather than rasterizing cards onto a single `<canvas>` bitmap, it renders an interactive **DOM + SVG scene graph** (`src/js/canvas/`) paired with Rust-side metadata indexing and rename link-rewriting (`src-tauri/src/metadata/`).

---

## Architecture & How It Works

A `.canvas` tab loads lazily into a workspace leaf and runs through a memoized, `requestAnimationFrame`-coalesced scene pipeline:

```text
Workspace Leaf (_loadCanvasTab in view_mounts.js)
   │
   ├─► api.readFile(tab.path)
   │      └─► parseCanvasFile(text) [canvas_parser.js]
   │             ├─ invalid / read failure ──► canvasLoadFailedTabs.add(tab.id) [blocks writes]
   │             └─ valid JSON Canvas 1.0  ──► { nodes, edges, _extra? }
   │
   └─► mountCanvasScene(leafId, sceneEl, containerEl, model, opts) [canvas.js]
          ├─► Per-leaf state in CANVAS_STATE (Map<leafId, state>)
          ├─► O(1) lookup indexes: _nodeById, _edgesByNode
          ├─► Viewport restore: localStorage['jasper-canvas-vp:<filePath>'] or _Camera.zoomToFit()
          │
          └─► requestCanvasFrame(state, { viewport, nodes/allNodes, edges/allEdges, menu })
                 ├─► _syncCanvasViewport()         ──► CSS transform + dot grid <pattern> + --zoom-multiplier
                 ├─► _syncCanvasNodes()            ──► viewport culling (>40 nodes), memoized DOM, node content
                 ├─► _syncCanvasEdges()            ──► cubic Bezier SVG paths, arrowheads, handles, labels
                 ├─► _syncCanvasInteractionLayer() ──► single shared 8-resizer + 4-port overlay
                 └─► _syncCanvasSelectionMenu()    ──► floating selection / edge toolbar
```

### 1. Scene Graph Layout (`src/js/canvas/render.js` & `src/styles/canvas.css`)

`mountCanvasScene` turns `[data-role="canvas-scene"]` (`div.canvas-wrapper`) into a layered scene:

1. **Background Grid (`svg.canvas-background`)**: Full-bleed SVG backed by a `<pattern id="canvas-dots-<leafId>">` whose `width`/`height` scale with `CANVAS_CONFIG.gridSpacing * scale` (doubling whenever `step < 10` px so zoomed-out dots never moiré) and whose `x`/`y` track `offsetX`/`offsetY`.
2. **World Layer (`div.canvas`)**: Positioned at `inset: 0` with `transform-origin: 0 0` and driven by a single CSS transform:
   ```css
   transform: translate(<offsetX>px, <offsetY>px) scale(<scale>);
   ```
   Simultaneously, `.canvas-wrapper` sets `--zoom-multiplier: max(1, 1 / scale)` so zoomed-out SVG stroke widths (`2px * var(--zoom-multiplier)`), arrowhead polygons, connection ports, resize hit targets, edge labels, and node/group headers remain legible and clickable.
3. **Edge & Snap SVG Layers**:
   - `svg.canvas-edges.canvas-edges-lines`: Each edge gets a `<g data-edge-id>` containing a wide transparent `path.canvas-interaction-path` (`22px * var(--zoom-multiplier)` hit target) underneath the visible `path.canvas-display-path`.
   - `svg.canvas-edges.canvas-edges-ends`: Holds arrowhead `<polygon class="canvas-path-end">` markers and, for the currently selected edge, draggable `circle.canvas-edge-endpoint` reconnect handles (`data-end="from"|"to"`).
   - `svg.canvas-snaps`: Ephemeral dashed alignment guide lines rendered while dragging or resizing.
4. **Edge Labels & Marquee Layers**:
   - `div.canvas-edge-labels`: Midpoint-anchored `.canvas-path-label-wrapper` pills scaled by `--zoom-multiplier`, supporting inline `contenteditable` editing.
   - `div.canvas-selection` (shift-drag marquee box) and `div.canvas-selection.mod-group-selection` (dashed bounding box around multi-selected nodes; dragging it moves the whole selection).
5. **Single Shared Interaction Layer (`div.canvas-node-interaction-layer`)**:
   Instead of attaching 12 handle DOM elements to every node, `_buildSharedInteractionLayer()` creates **one** overlay per board with 8 directional `.canvas-node-resizer` handles (`top`, `right`, `bottom`, `left`, `topright`, `bottomright`, `bottomleft`, `topleft`) and 4 `.canvas-node-connection-point` ports (`top`, `right`, `bottom`, `left`). `_syncCanvasInteractionLayer` positions it over either the single selected node or the hovered node (`state._hoverNodeId`), hidden when `readonly` or actively editing.
6. **Node Cards (`div.canvas-node`)**:
   Each visible node renders:
   - `div.canvas-node-container` → `div.canvas-node-content` + `div.canvas-node-placeholder` + `div.canvas-node-content-blocker` (blocks accidental inner clicks until the node is focused, i.e., single-selected or editing).
   - Optional `.canvas-node-label` (above `file` and `link` nodes; `Cmd/Ctrl+click` or double-click opens the target) or `.canvas-group-label` (for `group` nodes).
7. **Screen-Space Chrome (`src/js/canvas/menu.js`)**:
   - `.canvas-controls` (top-right): Read-only lock toggle, Snap-to-grid toggle, Zoom in / Reset zoom / Zoom to fit / Jump to group (shown only when groups exist) / Zoom out, and Undo / Redo buttons.
   - `.canvas-card-menu` (bottom-center, hidden in read-only mode): Clickable & draggable creation dock for Blank card, From note, Media, Add web link, and Add group.
   - `.canvas-menu-container`: Floating contextual action bar anchored above the selection bounding box or edge midpoint (color palette with presets `'1'`..`'6'` + custom `<input type="color">`, node/edge/group actions, arrange submenu, subpath picker, and inline URL/label prompt).

### 2. Memoized Dirty Tracking & Performance (`canvas.js`, `render.js`)

- **Coalesced `requestAnimationFrame` (`requestCanvasFrame`)**: Interactions (pan, zoom, drag, resize, edge drag) mark only what changed (`viewport`, `nodes` subset or `allNodes`, `edges` subset or `allEdges`, `menu`). One rAF flushes the batch.
- **Per-element property caching**: `_syncCanvasNodes` tracks `_lastX`, `_lastY`, `_lastW`, `_lastH`, `_lastZ`, `_lastColorKey`, and bitmask `_lastFlags` (`is-selected`, `is-focused`, `is-editing`, `is-placeholder`) on each DOM element, skipping style writes on unchanged nodes.
- **Content-key & render-sequence guards**: `renderCanvasNodeContent` keys `.canvas-node-content` via `dataset.contentKey` and increments `contentEl._renderSeq` before async IPC renders (Markdown, media, PDF, nested canvas, base query) so stale responses never overwrite newer state or unmounted nodes.
- **Semantic Zoom Placeholder (`zoomBreakpoint: 0.25`)**: When `scale < 0.25`, non-group, non-editing cards switch to `.is-placeholder`, clearing heavy DOM/Mermaid widgets (`_cleanupMermaidDiagrams`) and displaying a lightweight text summary.
- **Viewport Culling (`_CULL_NODE_THRESHOLD = 40`)**: On boards with more than 40 nodes, off-screen nodes (outside a `220px` world-space margin) and edges (both endpoints outside a `350px` margin, unless selected or draft) are detached from the DOM, keeping selected/editing nodes mounted. Re-entering nodes are re-attached in batches of `_MAX_ATTACH_PER_FRAME = 12` per rAF until caught up.

---

## Camera, Viewport & Persistence (`camera.js`, `canvas_persistence.js`)

- **Shared `_Camera` math**:
  - `worldFromScreen(viewState, canvas, clientX, clientY)` and `applyWheelZoom` (scale clamped to `CANVAS_CONFIG.minScale = 0.1` .. `CANVAS_CONFIG.maxScale = 4.0`).
  - `zoomToFit` and cubic-eased `animateTo` (`200 ms`, respects `prefers-reduced-motion: reduce`).
  - Wheel behavior (`interactions_keys.js`): `Ctrl/Cmd + wheel`, `Space + wheel`, or plain vertical wheel zooms around the cursor; `Shift + wheel` or trackpad 2D deltas pan horizontally/vertically; scrolling inside an overflowing `.canvas-node.is-focused .canvas-node-content` scrolls the card content instead of zooming. Single-finger touch pans; two-finger pinch zooms.
- **Per-file viewport persistence**: `_canvasSaveViewport` debounces (`250 ms`) `{ offsetX, offsetY, scale }` into `localStorage` under `jasper-canvas-vp:<filePath>`, restored on re-open in preference to `fitView`.

---

## Node Types & Rich Embeds (`node_content.js`, `node_embeds.js`)

| JSON Canvas `type` | Rendering & Editing Behavior | Additional Capabilities |
|---|---|---|
| **`text`** | Rendered via Rust `api.renderMarkdownFragment(rawText)` → sanitized (`ammonia` + `DOMPurify`) → `_rewriteMediaSrcs` + `runPostProcessors` inside `.canvas-node-markdown.reading-view-body`. Falls back to plaintext when running headless without Tauri. Double-click or `Enter`/`F2` opens inline `<textarea class="canvas-text-editor">` (`Esc` or blur commits). | Context/toolbar **Convert to note** (`_canvasConvertTextToFile`) writes a unique `.md` note in the vault and mutates the node in-place to `type: "file"`. Wikilinks inside rendered text open notes in the editor. |
| **`file`** | Resolved against `VAULT` (`_canvasResolveVaultFile`: exact → case-insensitive → basename). Missing targets show a `⚠` warning badge on `.canvas-node-label` and a fallback card. | Supports Markdown notes (full or `#Heading` / `#^blockId` via `_canvasExtractSubpath` + `_openCanvasSubpathPicker`), images/video/audio (`jasper-vault://`, images record `_aspectRatio` for proportional resize unless `Shift` is held), PDFs (`<iframe>` with optional `#page=N`), nested `.canvas` boards (mini SVG preview via `_canvasRenderMiniBoard`), and `.base` tables (`api.queryBase`). Saving an open note triggers `refreshCanvasFileEmbeds(tab.path)` from `editor_ui.js`. |
| **`link`** | Validates URL via `_canvasSafeHttpUrl` (`http:`/`https:` only; invalid schemes show an "Unsupported URL" badge). Renders domain card with "Open link" button. | Opens in Jasper's Web Viewer (`openUrlInWebViewer`) when enabled, otherwise via external `noopener noreferrer` anchor. |
| **`group`** | Sorted behind cards with negative z-index (`-max(1, round(w * h))`) so larger outer groups sit behind nested inner groups. Double-clicking `.canvas-group-label` edits inline; label foreground adapts via `_canvasIsLightColor` luminance check. | Supports background image (`background`) with `cover` / `ratio` / `repeat` (`backgroundStyle`). Dragging a group moves all contained nodes (`_canvasGroupContainsNode`); hold `Alt` while dragging to move only the group frame. **Jump to group** toolbar button smoothly pans/zooms to any group. |

---

## Edges & Bezier Geometry (`geometry.js`, `canvas_edges.js`, `canvas_context_menu.js`)

- **Auto-side routing (`_canvasAutoSide`)**: When `fromSide` or `toSide` is omitted, chooses `'top'` / `'right'` / `'bottom'` / `'left'` using the angle between node centers relative to the source/target aspect-ratio diagonal (`atan2(h, w)`).
- **Cubic Bezier (`_canvasEdgeBezier`)**: Offsets anchors by `CANVAS_EDGE_ARROW_OFFSET = 7px` when arrowheads are present, computes control points with `bend = clamp(hypot(p2 - p1) / 2, 70, 150)`, and evaluates the midpoint at `t = 0.5`: `(p1 + 3*c1 + 3*c2 + p2) / 8`.
- **Interactive Edge Creation & Reconnection**:
  - Dragging from any `.canvas-node-connection-point` creates a live `__draft__` edge and snaps to nearby node sides (`_canvasNearestConnectionSide`, `objectSnapDistance = 15`, skipping parent/child group self-loops).
  - Dropping a new edge on empty space opens `_openCanvasEdgeDropMenu`: **Add card**, **Add note from vault**, **Add media from vault**, plus up to 8 resolved outgoing `[[wikilinks]]` extracted from a source Markdown file node (`_canvasExtractWikiTargets`).
  - Clicking a selected edge again (or double-clicking it / its label) opens inline edge label editing. Selected edges also expose draggable `from`/`to` endpoint handles, start/end arrow toggles, direction swap, and color selection.

---

## Interactions, Snapping, Arrangement, Clipboard, Undo & Export

### Controls & Shortcuts (`interactions.js`, `interactions_keys.js`)

| Input / Shortcut | Action |
|---|---|
| Drag empty background / Middle-drag / Right-drag / `Space + drag` | Pan viewport |
| `Shift + drag` on background | Marquee selection |
| `Shift + click` node | Toggle node in multi-selection |
| Drag node / group / `.mod-group-selection` | Move selection (with alignment guides; hold `Alt`/`⌘` to suppress snap; hold `Alt` on group to leave children behind) |
| Drag `.canvas-node-resizer` | 8-direction resize (`minContainerDimension = 50`; preserves image/group `ratio` unless `Shift` is held) |
| Double-click bottom or right resizer | Auto-fit height or width to rendered content (`60..2000px` / `120..2000px`) |
| Double-click empty canvas | Create and immediately edit a new `text` card at cursor |
| `Enter` / `F2` (single text card selected) | Enter inline text editing |
| `Arrow` / `Shift + Arrow` | Nudge selected nodes by `5px` / `20px` |
| `Delete` / `Backspace` | Delete selected nodes (and incident edges) or selected edge |
| `⌘/Ctrl + A` / `D` / `C` / `X` / `V` | Select all / Duplicate / Copy / Cut / Paste |
| `⌘/Ctrl + Z` / `Shift + ⌘/Ctrl + Z` | Undo / Redo |
| `Shift + 1` / `Shift + 2` | Animate zoom to fit all nodes / fit selection |
| `Escape` | Commit active edit and clear selection |

### Alignment Snapping & Arrangement (`geometry.js`, `canvas_arrange.js`)
- `_canvasSnapPosition` tests left/center/right X and top/middle/bottom Y edges against visible non-dragged nodes within `15px` (`objectSnapDistance`), emitting `.canvas-snaps` guide lines and falling back to `20px` grid rounding when `state.snapToGrid` is enabled.
- `_canvasArrangeNodes` supports 11 layout commands (accessible from the floating **Arrange** submenu on multi-selections or a single group's contained children): `align-left`, `align-center`, `align-right`, `align-top`, `align-middle`, `align-bottom`, `distribute-h`, `distribute-v`, `justify-w`, `justify-h`, and `grid`.

### Clipboard & Drag-and-Drop (`canvas_clipboard.js`)
- Copy/cut writes `{"kind":"jasper-canvas-v1","nodes":[...],"edges":[...]}` to both `navigator.clipboard` / `clipboardData` and `localStorage['jasper-canvas-clipboard']`.
- Pasting plain text creates a `link` card for `http(s)://` URLs or a `text` card otherwise.
- Dragging items from the File Tree (`application/x-jasper-file`, wired in `src/js/ui/file_tree.js`), the bottom dock (`application/x-jasper-canvas-tool`), or plain text/URLs onto the canvas creates the corresponding node at the drop coordinates.

### Undo/Redo & HD PNG Export (`canvas_undo.js`, `canvas_export.js`)
- **Undo/Redo**: Deep-clones `{ nodes, edges, _extra }` snapshots up to `MAX_UNDO_DEPTH = 50`, preserving selection and `_extra` forward-compat metadata across undo/redo.
- **PNG Export (`exportCanvasPng`)**: Renders groups, Bezier edges, arrowheads, edge labels, card backgrounds, image cards (decoded from the file's bytes, since the cross-origin `<img>` would taint the canvas; an image that cannot be decoded shows its file name), and wrapped text onto a 2× offscreen `<canvas>` using the active theme's CSS tokens (`--canvas-bg`, `--canvas-card-bg`, `--canvas-card-border`, `--canvas-group-fill`, `--canvas-group-stroke`, `--canvas-edge`, `--text`, `--font-ui`).

---

## JSON Canvas 1.0 Persistence & Data Safety (`canvas_parser.js`, `canvas_persistence.js`)

- **Forward-Compatible Round-Tripping**:
  - `parseCanvasFile` validates JSON structure and known fields (`CANVAS_NODE_TYPES = {'text', 'file', 'link', 'group'}`, side/end/backgroundStyle enums) while capturing unknown root, node, and edge properties in `_extra`.
  - `serializeCanvasModel` writes tab-indented JSON (`JSON.stringify(payload, null, '\t')`), sorting groups largest-area-first followed by cards in `_zIndex` order, omitting default optional fields (`fromEnd: 'none'`, `toEnd: 'arrow'`, `backgroundStyle: 'cover'`), and merging `_extra` keys back in.
- **Debounced Write-Back & Flush**:
  - Edits mark `tab.dirty = true` and schedule a `500 ms` debounced `api.writeFile(tab.path, snapshot, tab)`, which is refused when the file changed since the edits began.
  - `flushCanvasSave(leafId)` (tab close) and `flushAllCanvasSavesNow()` (app quit / vault switch) commit any active inline text/edge/group-label edit before flushing dirty `.canvas` tabs.
  - `tab.content` always holds the newest canvas text: `saveActiveCanvasTab` sets it before the write, and `_keepLiveCanvasText` copies the live model over when a pane is rebuilt. Every mount parses `tab.content`, so stale text there would bring the old canvas back.
- **External Changes**:
  - If the file changes on disk while the tab has unsaved edits, its saves are held (`tab._conflict`, `src/js/ui/external_conflict.js`) until the user picks a version.
- **Load-Failed Write Guard (`canvasLoadFailedTabs`)**:
  - If `api.readFile` fails or `parseCanvasFile` throws in `view_mounts.js::_loadCanvasTab`, the tab ID is added to `canvasLoadFailedTabs` (kept out of the serialized tab object). Both `scheduleCanvasSave` and `saveActiveCanvasTab` refuse to write for any tab in that set so an unreadable or corrupt `.canvas` file is never overwritten by an empty placeholder.

---

## Rust Backend Integration

Although scene rendering lives in the frontend, `.canvas` files are first-class vault citizens on the Rust backend:

- **Vault Scanning (`crates/jasper-core/src/vault_io.rs`)**: `collect_indexable_files` collects both `.md` and `.canvas` files (and `collect_canvas_files` collects `.canvas` files specifically), skipping hidden dot-segments.
- **Metadata Indexing (`src-tauri/src/metadata/parser.rs::parse_canvas`)**:
  - `file` nodes emit `LinkRef` entries for their `file` path.
  - `group` nodes emit `LinkRef` entries for their `background` image path.
  - `text` nodes run through `parse_one(text)` so `[[wikilinks]]` and `#tags` inside canvas cards participate in backlinks, outgoing links, and tag search.
  - Malformed JSON yields empty metadata rather than an error.
- **Rename Link Rewriting (`src-tauri/src/metadata/rewriter.rs::rewrite_canvas_files`)**:
  - When a note, image, or folder is renamed with link updating enabled, Rust scans every `.canvas` file (skipping files `> MAX_TEXT_FILE_SIZE` of 10 MB), updates matching `file` node paths, `group.background` paths (including folder-prefix rewrites), and `[[wikilinks]]` inside `text` nodes, preserves all extra JSON fields, and writes back via `atomic_write`.

---

## Security Controls

- **HTML/Markdown Sanitization**: `text` and Markdown `file` cards pass through Rust `ammonia` (`render_markdown_fragment` / `render_markdown`) and frontend `DOMPurify` (`_sanitizeHtml`), followed by `_rewriteMediaSrcs` and `runPostProcessors`.
- **Action Delegation Guard**: `src/js/core/events.js::_isRenderedNoteContent` rejects `[data-action]` / `[data-table-action]` clicks inside `.canvas-node-markdown` (covered by `src/tests/data-action-guard-headless.html`).
- **URL & Path Containment**:
  - `link` nodes accept only `http:` and `https:` URLs (`_canvasSafeHttpUrl`); invalid schemes cannot render clickable links or open.
  - Vault media/backgrounds (`_canvasSafeVaultUrl`) reject non-vault-relative paths (`_canvasIsSafeRelPath`) before calling `api.getResourceUrl`, and `jasper-vault://` enforces per-window token validation, `resolve_in_vault`, and `CSP: sandbox`.

---

## Comparison with Obsidian Canvas

| Feature | Obsidian Canvas | Jasper Canvas |
|---|---|---|
| **Format** | JSON Canvas 1.0 (`.canvas`), unknown types dropped, extra fields preserved | Same (`parseCanvasFile` + `serializeCanvasModel` with `_extra` round-trip) |
| **Scene Engine** | DOM + SVG world layer with shared interaction overlay | Same (`canvas/render.js`, `canvas_edges.js`, `canvas.css`) |
| **Node Types** | `text`, `file` (notes, subpaths, media, PDF, nested canvas, `.base`), `link`, `group` | Same, including `#Heading`/`#^block` subpaths, nested canvas mini-SVG, `.base` table preview, and `group.backgroundStyle` (`cover`/`ratio`/`repeat`) |
| **Edges** | Cubic Beziers, auto-sides, arrowheads, labels, reconnect handles, empty-space drop menu with outgoing note links | Same |
| **Camera & Culling** | Smooth zoom-to-fit, semantic zoom placeholder, viewport culling on large boards, per-file viewport memory | Same (`zoomBreakpoint: 0.25`, `_CULL_NODE_THRESHOLD: 40`, `localStorage` viewport) |
| **Layout & Editing** | Align/distribute/grid, snap guides, 50-step undo, copy/paste, drag-drop, read-only lock, PNG export | Same (note: `exportCanvasPng` relies on `<a download>`; see [SECURITY.md §9](SECURITY.md#9-accepted-risks-and-open-items)) |
| **Link Graph & Renames** | Indexes card links/tags; updates `.canvas` refs on vault rename | Same (`parse_canvas` + `rewrite_canvas_files` in Rust) |

---

## Files & Module Map

### Frontend (`src/js/canvas/`, `src/styles/`, `src/tests/`)
| File | Role |
|---|---|
| [src/js/canvas/geometry.js](../src/js/canvas/geometry.js) | `CANVAS_CONFIG`, color normalization/contrast, Bezier edge math, auto-side, snapping, subpath extraction |
| [src/js/canvas/camera.js](../src/js/canvas/camera.js) | `_Camera` pan/zoom, `worldFromScreen`, `zoomToFit`, `animateTo`, `computeNodeBounds` |
| [src/js/canvas/render.js](../src/js/canvas/render.js) | DOM + SVG scene construction, memoized node sync, viewport culling, shared interaction layer |
| [src/js/canvas/node_content.js](../src/js/canvas/node_content.js) | `text`/`link`/`group` rendering, inline text & group label editing, Markdown/URL security helpers |
| [src/js/canvas/node_embeds.js](../src/js/canvas/node_embeds.js) | `file` embeds (Markdown + subpaths, media, PDF, nested `.canvas`, `.base`), group backgrounds, convert-to-note, swap-file |
| [src/js/canvas/canvas_edges.js](../src/js/canvas/canvas_edges.js) | SVG edge paths, arrowheads, endpoint reconnect handles, inline edge labels, snap guides, connect/reconnect drags |
| [src/js/canvas/canvas_arrange.js](../src/js/canvas/canvas_arrange.js) | Align, distribute, match size, and grid-pack operations + Align submenu |
| [src/js/canvas/canvas_context_menu.js](../src/js/canvas/canvas_context_menu.js) | Background/node/edge right-click menus, empty-space edge-drop menu, subpath picker, jump-to-group |
| [src/js/canvas/canvas_clipboard.js](../src/js/canvas/canvas_clipboard.js) | JSON/text/URL copy-cut-paste and File Tree / dock / text drag-and-drop |
| [src/js/canvas/menu.js](../src/js/canvas/menu.js) | Top-right controls, bottom creation dock, floating selection/edge toolbar, color picker, inline prompt |
| [src/js/canvas/interactions_keys.js](../src/js/canvas/interactions_keys.js) | Keyboard shortcuts, wheel zoom/pan, touch pan/pinch, double-click & hover handlers |
| [src/js/canvas/interactions.js](../src/js/canvas/interactions.js) | Pointer orchestration for pan, node/group drag, 8-dir resize + snap, marquee, edge selection |
| [src/js/canvas/canvas_parser.js](../src/js/canvas/canvas_parser.js) | JSON Canvas 1.0 parser, validation, `_extra` preservation |
| [src/js/canvas/canvas_persistence.js](../src/js/canvas/canvas_persistence.js) | JSON Canvas 1.0 serializer, debounced save, `canvasLoadFailedTabs` guard, viewport persistence, `refreshCanvasFileEmbeds` |
| [src/js/canvas/canvas_undo.js](../src/js/canvas/canvas_undo.js) | 50-depth undo/redo snapshot stack |
| [src/js/canvas/canvas_export.js](../src/js/canvas/canvas_export.js) | 2× offscreen 2D canvas PNG export |
| [src/js/canvas/canvas.js](../src/js/canvas/canvas.js) | Per-leaf `CANVAS_STATE`, `requestCanvasFrame` scheduler, `mountCanvasScene`, `disposeCanvasLeaf`, node CRUD |
| [src/js/workspace/view_mounts.js](../src/js/workspace/view_mounts.js) | `_loadCanvasTab` async loading & parse-failure guarding |
| [src/js/editor/editor_ui.js](../src/js/editor/editor_ui.js) | Calls `refreshCanvasFileEmbeds(tab.path)` on note save |
| [src/js/ui/file_tree.js](../src/js/ui/file_tree.js) | File tree drag-start payload (`application/x-jasper-file`) and `_remapOpenTabsForRename` |
| [src/styles/canvas.css](../src/styles/canvas.css) | Theme-token-backed styles for nodes, groups, edges, handles, chrome, and popovers |

### Rust Backend & Tests
| File | Role |
|---|---|
| [crates/jasper-core/src/vault_io.rs](../crates/jasper-core/src/vault_io.rs) | `collect_indexable_files` & `collect_canvas_files` |
| [src-tauri/src/metadata/parser.rs](../src-tauri/src/metadata/parser.rs) | `parse_canvas` for `file`, `group.background`, and `text` links/tags |
| [src-tauri/src/metadata/rewriter.rs](../src-tauri/src/metadata/rewriter.rs) | `rewrite_canvas_files` on file/folder rename |
| [src-tauri/src/metadata/tests.rs](../src-tauri/src/metadata/tests.rs) | Rust unit tests for canvas parsing and rename rewriting |
| [src/tests/canvas-headless.html](../src/tests/canvas-headless.html) | Core parse, mount, pan/zoom, load-failed guard, and debounced save tests |
| [src/tests/canvas-renderer-headless.html](../src/tests/canvas-renderer-headless.html) | DOM+SVG node/edge rendering, compatibility, and interaction tests |
| [src/tests/canvas-parity-headless.html](../src/tests/canvas-parity-headless.html) | Tier 1–3 parity suite (editing, wheel, groups, PNG export, culling, arrange, edges, clipboard, drop, persistence) |
| [src/tests/data-action-guard-headless.html](../src/tests/data-action-guard-headless.html) | Verifies `[data-action]` inside `.canvas-node-markdown` does not dispatch |

---

## Testing

```bash
# Rust canvas metadata & rename-rewriter tests
cargo test -p jasper metadata::tests

# Playwright headless canvas suites
npx playwright test src/tests/canvas-headless.spec.js src/tests/canvas-renderer-headless.spec.js src/tests/canvas-parity-headless.spec.js src/tests/data-action-guard-headless.spec.js
```
