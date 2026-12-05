# Jasper Design System

Reproducible design-system package for Jasper's native **Mineral Slate (dark)** & **Frost Paper (light)** visual language, aligned with Apple macOS HIG accessibility, contrast, and desktop ergonomics.

## Entry Points

- [DESIGN.md](DESIGN.md) — Portable visual specification and token definitions.
- [design.extensions.yaml](design.extensions.yaml) — Multi-theme dark/light hex tables (`jasper`, `obsidian`), accessibility thresholds, and elevation/z-index specs.
- [DESIGN.evidence.json](DESIGN.evidence.json) — Captured DOM observations, theme attribution, and token provenance.
- [theme.json](theme.json) — Machine-readable token rows, component cards, and starter template manifest.
- [styles.css](styles.css) — Generated CSS custom properties + shared component recipes.
- [foundations/tokens.html](foundations/tokens.html) — Generated token swatch and variable preview.
- Component examples (each includes a Dark / Light preview toggle):
  - [components/buttons.html](components/buttons.html)
  - [components/inputs.html](components/inputs.html)
  - [components/surfaces.html](components/surfaces.html)
  - [components/modals.html](components/modals.html)
- Starter template:
  - [templates/workspace/index.html](templates/workspace/index.html)

## App Stylesheet Mapping

Jasper's live app stylesheets live in `src/styles/`:
- `src/styles/base.css` — Semantic alias layer (`--bg`, `--sidebar-bg`, `--modal-bg`, `--panel-bg`, `--hover-bg`, `--active-bg`, `--border`, `--border-subtle`, `--overlay-bg`, `--text`, `--text-muted`, `--text-faint`, `--accent*`, `--accent-text`, `--shadow-*`, `--radius-*`, `--space-*`, `--z-*`, `--graph-*`, `--canvas-*`) + `@media (prefers-reduced-motion: reduce)` and `@media (prefers-contrast: more)`.
- `src/styles/themes.css` — Raw palette definitions for `jasper` (default), `obsidian`, and `shadcn` in `.theme-dark` and `.theme-light`, plus the `body.theme-community` Obsidian compatibility layer.
- `src/styles/layout.css` & `src/styles/components.css` — Standardized layout chrome, `>= 20px × 20px` desktop hit targets, modals, inputs, menus, tooltips, toasts, and settings panels.

## Regenerate & Verify

To edit tokens, update `DESIGN.md`, synchronize `theme.json`, and run:

```sh
node scripts/build-design-system.mjs .
node scripts/build-design-system.mjs . --check
```

Fonts use system UI and monospace stacks (`SF Pro Text` / `-apple-system`, `SF Mono`), so all previews render offline with zero external network requests.
