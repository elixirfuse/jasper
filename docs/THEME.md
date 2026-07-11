# Theming

Jasper's look is controlled by CSS custom properties (variables). This document
covers how the theme system is structured, the variables you can set, and how to
write a community theme.

## Two axes

Theming has two independent axes, both applied on `<html>` by
`src/js/themes.js` and persisted globally in `jasper.json`:

| Axis | Setting | Applied as | Values |
|---|---|---|---|
| **Named theme** | `css_theme` | `data-theme` attribute on `<html>` | `shadcn` (default), `obsidian`, or a community folder name |
| **Color scheme** | `theme` | `.theme-dark` / `.theme-light` class on `<html>` **and** `<body>` | `system` (follow OS), `light`, `dark` |

They combine: e.g. `data-theme="obsidian"` + `.theme-light` is the Obsidian
palette in light mode. `system` follows the OS appearance and switches live.

Both are set in **Settings → Appearance**: "Base color scheme" (the scheme) and
"Themes" (the named theme + a "Manage" button that opens the themes folder).

## Built-in themes

- **`shadcn`** (default) — a neutral OKLCH scale (shadcn/ui's palette), dark and light.
- **`obsidian`** — Jasper's original palette (`#1e1e1e` bg / `#dcddde` text), which
  matches Obsidian's default dark; also has a light variant.

Built-in palettes live in `src/styles/themes.css`, keyed by selector:

```css
:root[data-theme="shadcn"].theme-dark  { /* raw palette */ }
:root[data-theme="shadcn"].theme-light { /* raw palette */ }
:root[data-theme="obsidian"].theme-dark  { /* raw palette */ }
:root[data-theme="obsidian"].theme-light { /* raw palette */ }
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

`base.css` `:root` also holds the shadcn-dark values as the pre-JS fallback, so
the first paint (before `themes.js` runs) is correct.

> **Note:** `src/styles/canvas.css` uses literal colors (no variables), so the
> canvas view does **not** follow a theme/scheme swap yet. Known limitation.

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

Under a community theme the named-theme baseline stays `data-theme="shadcn"`, so
any Jasper token you do **not** override falls back to a sensible shadcn value.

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
| `--text` | primary text |
| `--text-muted` | secondary text |
| `--text-faint` | faint text |
| `--accent` | brand/accent (also user-set; see note) |
| `--accent-hover` | accent hover |
| `--link` | links |
| `--warning` | errors / destructive |
| `--radius` | corner radius |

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

## Files (for contributors)

| File | Role |
|---|---|
| `src/styles/base.css` | semantic alias layer + pre-JS fallback |
| `src/styles/themes.css` | raw palettes per theme×scheme + `body.theme-community` alias layer |
| `src/js/themes.js` | `applyTheme` / `applyColorScheme` / control wiring / community inject |
| `src-tauri/src/themes.rs` | scan, manifest validation, remote-reference guard |
| `src-tauri/src/commands/themes.rs` | `list_themes` / `read_theme_css` / `open_themes_folder` |
