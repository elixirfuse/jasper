---
version: alpha
name: Jasper
colors:
  background: "#141312"
  foreground: "#efece7"
  sidebar: "#1b1918"
  card: "#211f1d"
  popover: "#262421"
  secondary: "#2e2b28"
  active-bg: "#383430"
  muted-foreground: "#a6a097"
  text-faint: "#928c84"
  border: "rgba(239, 236, 231, 0.12)"
  accent: "#c04a27"
  accent-hover: "#a33f21"
  accent-text: "#f0997e"
  accent-foreground: "#ffffff"
  link: "#6ab0b8"
  destructive: "#eb6f67"
  success: "#52ad7e"
  warning-amber: "#e09f43"
  graph-bg: "#0f0e0d"
  canvas-bg: "#11100f"
typography:
  ui:
    fontFamily: "'SF Pro Text', 'Segoe UI Variable Text', 'Segoe UI', system-ui, -apple-system, 'Ubuntu', 'Cantarell', 'Noto Sans', sans-serif"
    fontSize: 14px
  md:
    fontSize: 13.5px
  sm:
    fontSize: 13px
  xs:
    fontSize: 11.5px
  title:
    fontSize: 30px
  editor:
    fontFamily: "'SF Pro Text', 'Segoe UI Variable Text', 'Segoe UI', system-ui, -apple-system, 'Ubuntu', 'Cantarell', 'Noto Sans', sans-serif"
    fontSize: 16px
  mono:
    fontFamily: "'SF Mono', 'Cascadia Mono', 'Cascadia Code', ui-monospace, 'Ubuntu Mono', 'Liberation Mono', 'DejaVu Sans Mono', Consolas, monospace"
spacing:
  xs: 4px
  sm: 8px
  md: 12px
  lg: 16px
  xl: 20px
  2xl: 24px
  ribbon-width: 44px
  header-height: 40px
  status-height: 26px
rounded:
  xs: 3px
  sm: 4px
  md: 6px
  lg: 8px
  full: 9999px
motion:
  fast: 120ms
  normal: 180ms
components:
  button-primary:
    backgroundColor: "#c04a27"
    color: "#ffffff"
    borderRadius: 4px
  input:
    backgroundColor: "#2e2b28"
    borderColor: "rgba(239, 236, 231, 0.36)"
    borderRadius: 6px
  modal:
    backgroundColor: "#262421"
    borderColor: "rgba(239, 236, 231, 0.12)"
    borderRadius: 8px
  tag:
    color: "#f0997e"
    borderRadius: 9999px
---

## Overview

Jasper is a local-first desktop markdown knowledge workspace (Tauri v2) built around a **Warm Basalt** dark surface hierarchy and **Warm Alabaster** light surface hierarchy. A single user-configurable brand accent (**Jasper Terracotta** `#c04a27` default, with 6 mineral swatches) anchors selection, focus, and primary action while keeping reading and editing calm and legible.

## Colors

Jasper separates **named theme** (`data-theme="jasper" | "slate" | "obsidian" | "shadcn" | <community>`) from **color scheme** (`.theme-dark` | `.theme-light` on `<html>` and `<body>`), defaulting to `system` appearance with native `color-scheme` declaration (`light dark`). Full multi-theme dark and light hex values live in [design.extensions.yaml](design.extensions.yaml).

- **Canvas & Editor (`colors.background`)**: Warm Basalt `#141312` (dark) / Warm Alabaster `#faf8f5` (light).
- **Chrome (`colors.sidebar`)**: Ribbon, header bar, side docks, and status bar (`#1b1918` dark / `#f1eee8` light).
- **Elevated Surfaces (`colors.card`, `colors.popover`)**: Properties panel (`#211f1d` dark / `#f4f1eb` light) and overlays (`#262421` dark / `#ffffff` light) for modals, menus, tooltips, and toasts.
- **Accent Role Split (`colors.accent` vs. `colors.accent-text`)**: `colors.accent` (`#c04a27`) is reserved for **filled surfaces** with `colors.accent-foreground` (`#ffffff`, 4.95:1) and border indicators. `colors.accent-text` (`color-mix(in oklab, var(--accent) 52%, #ffffff)` dark / `82%, #000000` light) is used for foreground text, tags, active icons, and syntax keywords.
- **Semantic Status (`colors.destructive`, `colors.success`, `colors.warning-amber`, `colors.link`)**: Destructive (`#eb6f67` dark / `#b42820` light), Success (`#52ad7e` / `#217349`), Caution (`#e09f43` / `#9e5f0d`), and Mineral Teal hyperlinks (`#6ab0b8` dark / `#1d6b73` light).
- **Graph & Canvas (`colors.graph-bg`, `colors.canvas-bg`)**: Spatial view backgrounds synchronized with the active theme and color scheme.

## Typography

- **Cross-OS Native UI (`typography.ui`)**: `'SF Pro Text', 'Segoe UI Variable Text', 'Segoe UI', system-ui, -apple-system, 'Ubuntu', 'Cantarell', 'Noto Sans', sans-serif` (`14px` root, `13.5px` dialogs/inputs, `13px` dense lists/controls, `11.5px` status bar/badges with `tabular-nums`). `-webkit-font-smoothing: antialiased` is scoped to `body.platform-mac`.
- **Decoupled Editor & Reading Prose (`typography.editor`, `data-reading-font`)**: Supports 3 one-click Reading Presets (**Studio Sans**, **Editorial Serif**, **Writer Mono**) plus custom OS fonts (`16px` `--font-size-editor`, `1.68` line-height synchronized across both CM6 and Reading View, `66ch` max measure, `30px` inline title with `-0.025em` tracking and `700` weight).
- **Code & Shortcuts (`typography.mono`)**: `'SF Mono', 'Cascadia Mono', 'Cascadia Code', ui-monospace, 'Ubuntu Mono', 'Liberation Mono', 'DejaVu Sans Mono', Consolas, monospace` for `<kbd>`, inline code, code blocks, and command shortcuts.

## Layout

- **Spacing Scale**: `4px` (`xs`), `8px` (`sm`), `12px` (`md`), `16px` (`lg`), `20px` (`xl`), `24px` (`2xl`).
- **Window Chrome**: `44px` ribbon, `40px` header bar, `36px` tab strip, `260px` collapsible side docks, `26px` status bar.
- **macOS Safe Area**: When `body.platform-mac.titlebar-overlay` is active, `--traffic-light-inset: 78px` offsets header controls and shifts the ribbon down by `--header-h` so traffic lights never collide with chrome.
- **Desktop Hit Targets**: All interactive buttons enforce a minimum `24px × 24px` hit target (`.tab-close`, `.status-btn`, `.hk-action-btn` at `24px`; toolbar buttons `24px–36px`; coarse-pointer targets scale up to `28px–36px`).
- **Optional Title Bar**: `.tab-title-bar` stays hidden by default and reveals only when the user enables "Show tab title bar".

## Elevation & Depth

- **Surface Step Model**: Canvas (`#141312`) → Sidebar (`#1b1918`) → Card (`#211f1d`) → Popover (`#262421`).
- **Shadows & Layers**: Tooltips `--shadow-sm` (`z-index: 400`), menus/toasts `--shadow-md` (`300`/`500`), modals `--shadow-lg` (`200`) over `--overlay-bg` scrim.

## Shapes

- **Radius Discipline**: `3px` micro chips and `<kbd>` (`rounded.xs`), `4px` buttons, selects, and tabs (`rounded.sm`), `6px` inputs, menus, cards, and toasts (`rounded.md`), `8px` modals and dialogs (`rounded.lg`), `9999px` toggles and pill tags (`rounded.full`).

## Motion & Micro-interaction

- **Durations & Easing**: `120ms cubic-bezier(0.16, 1, 0.3, 1)` (`motion.fast`) for hover/focus color, surface transitions, compact dialogs, and chevron flips; `180ms cubic-bezier(0.16, 1, 0.3, 1)` (`motion.normal`) for toggles, toasts, and modal arrivals; `100ms` for context menus.
- **Reduced Motion**: `@media (prefers-reduced-motion: reduce)` (overridable via `data-reduce-motion="off"`) removes spatial movement (`translate`/`scale`/rotation transitions and continuous spin animations) and disables smooth scrolling, while preserving gentle non-vestibular opacity fades (`fadeOpacityOnly`, `120ms ease-out`) and color/background/border feedback.

## Voice & Content Strategy

- Use concise, specific verb labels ("Create", "Delete", "Register", "Install from folder") and localize every UI string across all 16 supported translation dictionaries via `I18n.t(...)` and `data-i18n-*` attributes.

## Components

- **Interactive States**: All controls implement explicit **Default**, **Hover** (`--hover-bg` / `--accent-hover`), **Pressed / Active** (`--active-bg`), **Focus-visible** (`2px solid var(--ring)` or `--accent` + `--accent-soft`), **Selected** (`--active-bg` + `--accent-text`), **Disabled** (`opacity: 0.45`, `cursor: not-allowed`), **Loading** (`.graph-loading` / `.canvas-loading` / disabled submit), and **Error** (`--destructive` / `--danger-soft` + inline/alert surface) states. Under `@media (prefers-contrast: more)`, borders and inputs step up to `--text-muted`.
- **Accessible Labels**: Every icon-only `<button>` carries `aria-label` (and `data-i18n-aria-label` when localized) so VoiceOver retains a name even when hover suppresses `title`.
- **Modals**: `overscroll-behavior: contain`, `border-radius: var(--radius-lg)`, semantic `<h2>` dialog headings following `<h1>` `.inline-title`, and clear Cancel / Escape dismissal.
- **Theme-Aware Views**: Context menus, tooltips, toasts, CodeMirror, Graph View, and JSONCanvas read semantic CSS tokens across dark, light, and community themes.

## Do's and Don'ts

- Do keep `--accent` (`#c04a27`) on filled CTA surfaces and `--accent-text` on text, tags, and active icons so every text pair stays ≥ 4.5:1.
- Do mirror `aria-label` / `data-i18n-aria-label` onto every icon-only button.
- Don't hardcode `#2a2a2a`, `#1a1a1a`, `#333`, or `#fff` in component CSS when a semantic token exists.
- Don't mix display serifs and sans-serifs abruptly between Edit and Reading views without user selection.
- Don't ship inline `style="..."` layout blocks or reference undefined variables (`--font-sans`, `--text-normal`, `--text-accent`).
