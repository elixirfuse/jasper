# Theming

Jasper's look is controlled by CSS custom properties (variables). This document
covers how the theme system is structured, the variables you can set, and how to
write a community theme.

## Two axes

Theming has two independent axes, both applied on `<html>` by
`src/js/core/themes.js` and persisted globally in `jasper.json`:

| Axis | Setting | Applied as | Values |
|---|---|---|---|
| **Named theme** | `css_theme` | `data-theme` attribute on `<html>` | `jasper` (default), `slate`, `obsidian`, `shadcn`, or a community folder name |
| **Color scheme** | `theme` | `.theme-dark` / `.theme-light` class on `<html>` **and** `<body>` | `system` (follow OS), `light`, `dark` |

They combine: e.g. `data-theme="obsidian"` + `.theme-light` is the Obsidian
palette in light mode. `system` follows the OS appearance and switches live.
Native OS surfaces (scrollbars, `<select>` menus, range sliders, color pickers)
synchronize via `<meta name="color-scheme" content="light dark">` in
`src/index.html` and `color-scheme: dark` / `light` on `:root.theme-dark` /
`:root.theme-light`.

Both are set in **Settings → Appearance**: "Base color scheme" (the scheme) and
"Themes" (the named theme + a "Manage" button that opens the themes folder).
Appearance also includes 6 curated mineral accent swatches (default **Jasper Terracotta**
`#c04a27`, persisted per-vault in `.jasper/appearance.json`) and 3 **Reading typography**
presets (`Studio Sans`, `Editorial Serif`, `Writer Mono` via `data-reading-font` and
per-vault `reading_font_preset`, paired with decoupled `--font-size-editor`).

## Built-in themes

- **`jasper`** (default) — **Jasper Mineral**: **Warm Basalt** dark (`#141312` canvas / `#1b1918` sidebar / `#efece7` ink) and **Warm Alabaster** light (`#faf8f5` paper / `#f1eee8` sidebar / `#1f1d1a` ink), default **Jasper Terracotta** accent (`#c04a27`), and Mineral Teal prose links (`#6ab0b8` dark / `#1d6b73` light).
- **`slate`** — **Mineral Slate** dark (`#111215`) and **Frost Paper** light (`#ffffff` / `#f4f5f7`) cool precision neutrals.
- **`obsidian`** — Classic Obsidian dark (`#1e1e1e`) and moonstone light (`#ffffff`), WCAG AA contrast tuned.
- **`shadcn`** — Monochrome OKLCH neutral scale, dark and light, WCAG AA contrast tuned.

Built-in palettes live in `src/styles/themes.css`, keyed by selector:

```css
:root[data-theme="jasper"].theme-dark    { /* raw palette */ }
:root[data-theme="jasper"].theme-light   { /* raw palette */ }
:root[data-theme="slate"].theme-dark     { /* raw palette */ }
:root[data-theme="slate"].theme-light    { /* raw palette */ }
:root[data-theme="obsidian"].theme-dark  { /* raw palette */ }
:root[data-theme="obsidian"].theme-light { /* raw palette */ }
:root[data-theme="shadcn"].theme-dark    { /* raw palette */ }
:root[data-theme="shadcn"].theme-light   { /* raw palette */ }
```

## How the CSS layers fit together

Two layers (Obsidian's model):

1. **Semantic alias layer** — `src/styles/base.css` `:root`. Stable names the UI
   actually consumes (`--bg`, `--text`, `--primary`, …), defined as `var()` of
   the raw palette (e.g. `--bg: var(--background)`). This layer never changes per
   theme, so `components.css`/`layout.css` need no edits when a theme is added.
2. **Raw palette layer** — `src/styles/themes.css`. Only the raw values, redefined
   per `data-theme` × scheme. Adding a color token to a theme means editing the
   `:root[data-theme]` blocks, not `base.css`.

`base.css` `:root` also holds the `jasper`-dark (Warm Basalt) values as the pre-JS fallback, so
the first paint (before `themes.js` runs) is correct. Dynamic accent tints (`--accent-text`,
`--accent-hover`, `--accent-soft`, `--accent-border`, `--bg-selection`, `--danger-soft`,
`--danger-border`) derive via `color-mix(in oklab, ...)` so neutrals stay true without
hue-shift artifacts. It also implements `scrollbar-color` (with `@supports not (scrollbar-color: auto)`
WebKit fallback), `@media (prefers-reduced-motion: reduce)`, `@media (prefers-contrast: more)`,
and `@media (forced-colors: active)`.

> **Note:** Standardized tokens and component specifications are documented in
> [design-system/DESIGN.md](../design-system/DESIGN.md). `canvas/render.js`
> renders boards as a DOM + SVG scene styled directly by `src/styles/canvas.css`
> (`--canvas-*`, `--canvas-color-1..6`, `--canvas-dot-pattern`, `--zoom-multiplier`),
> `canvas/canvas_export.js` reads `--canvas-*` tokens when rasterizing HD PNGs, and
> `graph/graph.js` redraws via `_redrawThemedCanvases()` when the theme or color
> scheme changes.

## Writing a community theme

A community theme is a folder in the vault:

```
<vault>/.jasper/themes/<name>/
  manifest.json
  theme.css
```

`<name>` is the folder name. It appears in the Themes dropdown and becomes the
`data-theme` value, so keep it to letters, numbers, spaces, `_`, and `-`
(`^[a-z0-9][a-z0-9 _-]{0,63}$`, case-insensitive).

### `manifest.json`

Obsidian-compatible shape. All four fields are **required and non-empty**, and
`name` **must equal the folder name** (Jasper rejects the theme otherwise):

```json
{
  "name": "My Theme",
  "version": "1.0.0",
  "minAppVersion": "0.1.0",
  "author": "Your Name"
}
```

### `theme.css`

A single stylesheet. When the theme is active, Jasper injects it into a
`<style>` element and sets `body.theme-community`, which activates an
Obsidian→Jasper variable alias layer. That means you can style with **either**
Jasper's variable names **or** Obsidian's — the common Obsidian names are mapped
onto Jasper tokens for you.

Scope your rules to `body` or `.theme-dark` / `.theme-light` (Obsidian's
convention); Jasper sets those classes on `<body>` too so your selectors match.

```css
/* Using Obsidian variable names (mapped automatically): */
body.theme-dark {
  --background-primary:   #0a1929;
  --background-secondary: #12263a;
  --text-normal:          #e6f1ff;
  --background-modifier-border: #1e3a52;
}

/* Or set Jasper tokens directly (see the reference below): */
body.theme-dark {
  --bg:    #0a1929;
  --panel-bg: #12263a;
  --text:  #e6f1ff;
}
```

Under a community theme the named-theme baseline stays `data-theme="jasper"`, so
any Jasper token you do **not** override falls back to a sensible neutral value.

### Security: no remote resources

`theme.css` is untrusted (a vault is often a synced folder). **A theme that
references a remote resource is rejected entirely** — it will not load, and a
toast reports the failure. Specifically, Jasper refuses any `theme.css`
containing:

- `@import` (in any form), or
- a `url(...)` targeting `http:`, `https:`, or protocol-relative `//`.

Allowed: relative paths, `data:` URIs, `jasper-vault:` and `asset:` schemes.
**Bundle your assets** (fonts, images) locally, exactly like Obsidian's theme
policy. This is enforced in the backend (`read_theme_css`) and mirrored in the
frontend; the webview CSP also blocks off-origin fetches as the primary control,
so remote references cannot exfiltrate even if they slipped through.

## Hot reload

Editing a theme's `theme.css`, or adding/removing a theme folder, is picked up
live (the vault watcher emits `vault://themes-changed`): the active community
theme re-injects and the Themes dropdown refreshes without a restart.

## Variable reference

### Jasper semantic tokens (what the UI reads)

Defined in `src/styles/base.css`. Override these directly, or use the Obsidian
names in the mapping table below.

| Token | Role |
|---|---|
| `--bg` | app background |
| `--sidebar-bg` | left sidebar / file tree |
| `--panel-bg` | panels, cards |
| `--modal-bg` | modals, popovers |
| `--hover-bg` | hover surface |
| `--active-bg` | active/selected surface |
| `--border` | borders, dividers |
| `--border-subtle` | subtle row dividers inside lists/settings |
| `--overlay-bg` | modal backdrop scrim |
| `--text` | primary text |
| `--text-muted` | secondary text |
| `--text-faint` | faint text |
| `--accent` | brand/accent fill (also user-set; see note) |
| `--accent-foreground` | text/icons on accent surfaces |
| `--accent-text` | accessible accent foreground for text, tags, icons, and syntax |
| `--accent-hover` | accent hover (derived via `color-mix(in oklab, ...)` from `--accent`) |
| `--accent-soft` | tinted accent fill (tags, focus glow) |
| `--accent-border` | tinted accent border |
| `--bg-selection` | editor text selection tint |
| `--link` | links |
| `--warning` | errors / destructive (aliased to `--destructive`) |
| `--caution` / `--warning-amber` | non-destructive warning states |
| `--success` | success / valid states |
| `--info` | informational states |
| `--danger-soft` | tinted destructive hover fill |
| `--danger-border` | destructive button border |
| `--scrollbar-thumb`, `--scrollbar-track` | native `scrollbar-color` & legacy WebKit scrollbar colors |
| `--font-ui`, `--font-editor`, `--font-mono` | cross-OS font stacks (`data-reading-font="serif"\|"mono"` overrides `--font-editor`) |
| `--font-size`, `--font-size-editor` | decoupled UI chrome (`14px`) vs. editor/reading (`16px`) sizing |
| `--radius`, `--radius-xs`..`--radius-full` | corner radius scale (`3px`, `4px`, `6px`, `8px`, `9999px`) |
| `--space-1`..`--space-6` | spacing scale (`4px`..`24px`) |
| `--shadow-sm`, `--shadow-md`, `--shadow-lg` | elevation shadows |
| `--z-local`, `--z-modal`, `--z-popover`, `--z-menu`, `--z-tooltip`, `--z-toast` | z-index layers |
| `--graph-bg`, `--graph-label` | graph view surface and node labels |
| `--canvas-bg`, `--canvas-card-bg`, `--canvas-card-border`, `--canvas-group-fill`, `--canvas-group-stroke`, `--canvas-edge`, `--canvas-header-fg` | JSONCanvas view surfaces and strokes |
| `--canvas-color-1`..`--canvas-color-6`, `--canvas-dot-pattern` | JSON Canvas preset node/edge accents (`1`–`6`) and background dot grid (`src/styles/canvas.css`) |

The shadcn-named raw tokens (`--background`, `--foreground`, `--card`,
`--popover`, `--primary`, `--secondary`, `--muted`, `--muted-foreground`,
`--destructive`, `--input`, `--ring`, `--sidebar*`) are also available.

> **Accent is special:** the user's accent color is injected as an inline style
> on `<html>` and always wins, so `--accent` (and `--toggle-on`) are intentionally
> **not** overridable by a theme. Setting Obsidian's `--interactive-accent` in a
> community theme has no effect on the accent — this is by design, so the user's
> chosen accent persists across themes.

### Obsidian → Jasper mapping (community themes)

When `body.theme-community` is active, these Obsidian variables map onto Jasper
tokens. Set the Obsidian name and Jasper picks it up:

| Obsidian variable | Jasper token |
|---|---|
| `--background-primary` | `--bg` |
| `--background-secondary` | `--panel-bg`, `--sidebar-bg` |
| `--background-modifier-hover` | `--hover-bg` |
| `--background-modifier-active-hover` | `--active-bg` |
| `--background-modifier-border` | `--border` |
| `--text-normal` | `--text` |
| `--text-error` | `--warning` |
| `--text-muted` | `--text-muted` (same name) |
| `--text-faint` | `--text-faint` (same name) |

Any Jasper token not covered here can be set directly by its Jasper name.

### Obsidian 1.13–1.16 Compatibility

Jasper tracks Obsidian's 1.13–1.16 theme CSS variable updates:

- **`--callout-color` is a standard CSS color (1.13+ breaking change):** Themes must define `--callout-*` and `--callout-color` as standard CSS colors (`#rrggbb`, `rgb(...)`, `oklch(...)`, or semantic variables such as `var(--info)`), **not** bare comma-separated RGB triplets (`255, 0, 0`). Jasper computes callout backgrounds and borders using `color-mix(in oklab, var(--callout-color) ...)`, and also honors `--callout-content-indent` (1.16.0). Legacy triplets degrade instead of breaking: the callout background still tints through an `rgba(var(--callout-color), 0.1)` gradient fallback, but the title text falls back to the body color, so update the value to a full color.
- **Mermaid / Pele variable bridge:** Jasper renders Mermaid code fences using Pele (`src/vendor/pele.min.js`). Inside `.reading-view-body .mermaid-diagram`, `--pele-*` tokens automatically read from Obsidian's `--mermaid-*` variables (`--mermaid-background`, `--mermaid-text-color`, `--mermaid-muted-color`, `--mermaid-line-color`, `--mermaid-surface`, `--mermaid-surface-alt`, `--mermaid-border-color`, `--mermaid-accent`, `--mermaid-error`, `--mermaid-critical`, `--mermaid-radius`, `--mermaid-title-weight`, `--mermaid-heading-weight`, `--mermaid-bold-weight`, and `--font-mermaid`).
- **New UI component tokens (1.14–1.16):** Jasper provides and consumes `--tooltip-*` (`.tooltip`), `--notice-*` (`#toast`), `--hotkey-*` (`kbd`), `--tab-inner-*` & `--tab-container-*` (`.tab`, `.tab-active`, `.tab-bar`, `.workspace-tabs`), and `--footnote-ref-*` (`--footnote-ref-background`, `--footnote-ref-color`, `--footnote-ref-radius`, `--footnote-ref-size`, `--footnote-ref-heading-size`).
- **Highlight colors (`==🔴 text==`):** reading-view `<mark class="hl-red|hl-orange|hl-yellow|hl-green|hl-blue|hl-purple">` reads `--highlight-red` … `--highlight-purple`, defined in every built-in theme × scheme block. Plain `==text==` uses Obsidian's `--text-highlight-bg` when a theme sets it, else `--highlight-yellow`.
- **Zero-specificity community cascade:** `src/styles/themes.css` defines a `:where(body.theme-community)` pass so community themes that only set core surfaces (`--background-primary`, `--text-normal`, `--text-error`, etc.) automatically update `--tooltip-*`, `--notice-*`, `--mermaid-*`, and `--callout-*`, while explicit theme overrides for any of those exact tokens always win.
- **Structural DOM notes (1.16.0):** Built-in sidebar Views use Obsidian-aligned `.view-content` containers, and callouts/prosemirror blocks are styled cleanly alongside RTL/LTR `dir="auto"` content flow.

## Files (for contributors)

| File | Role |
|---|---|
| `src/styles/base.css` | semantic alias layer + pre-JS fallback |
| `src/styles/themes.css` | raw palettes per theme×scheme + `body.theme-community` alias layer |
| `src/styles/obsidian-compat.css` | documented app-side Obsidian CSS variables jasper does not define natively (plugin/theme compat contract), on `body` in zero-specificity `:where` layers. Gray ramp and accent derive from jasper's raw palette tokens only (an Obsidian-named anchor would cycle with themes that restate Obsidian's derivations). `--accent-h/s/l` and `--color-*-rgb` are written inline on `<body>` by `themes.js::_syncCompatDerivedVars`. Guarded by `src/tests/obsidian-compat-css.spec.js` and `themes-headless` |
| `src/js/core/themes.js` | `applyTheme` / `applyColorScheme` / control wiring / community inject |
| `src-tauri/src/themes.rs` | scan, manifest validation, remote-reference guard |
| `src-tauri/src/commands/themes.rs` | `list_themes` / `read_theme_css` / `open_themes_folder` |
