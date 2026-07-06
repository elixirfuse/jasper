/* ═══════════════════════════════════════════════════════
   JASPER UI — colors.js
   Folder coloring + accent helpers for the graph view (§12 directory-based coloring).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Fixed palette for non-root folders, cycled in first-seen order. Chosen for
// hue spread against the purple `--accent` root color. `__root` is special:
// it always takes the live `--accent` CSS var (user-configurable via settings),
// so the biggest bucket tracks the rest of the UI's accent.
const FOLDER_PALETTE = [
  '#3b82f6', '#10b981', '#f59e0b', '#ef4444',
  '#8b5cf6', '#06b6d4', '#ec4899', '#84cc16',
];

// Top-level folder of a vault-relative path. Files at the vault root (no `/`)
// share the '__root' bucket. rel_path is built forward-slashed and vault-relative
// in fsio.rs, so a simple split is correct — no platform path handling here.
function _folderOf(relPath) {
  // Defensive: a stray in-memory VAULT entry (created before it hits disk)
  // has no rel_path; bucket it as root rather than throwing the render loop.
  if (!relPath) return '__root';
  const idx = relPath.indexOf('/');
  return idx < 0 ? '__root' : relPath.slice(0, idx);
}

// Human-readable label for a folder bucket: the '__root' sentinel reads as
// "root", every other folder as "<name>/". Single source of truth so the
// legend rows (filters.js) and the node tooltip (tooltip.js) can't drift.
function _folderLabel(folder) {
  return folder === '__root' ? 'root' : folder + '/';
}

// Assign each folder a stable color. `__root` always takes the live `--accent`
// (read from the DOM so a user-customized accent wins); other folders cycle
// FOLDER_PALETTE in first-seen order across `files`. Mutates `out` and returns
// it so the caller can pass the leaf's `folderColors` directly.
function _computeFolderColors(files, out) {
  const accent = _readAccent();
  let paletteIdx = 0;
  // Set (not a plain object) so a folder literally named `toString`/`constructor`/
  // `__proto__` isn't treated as already-seen via an Object.prototype member.
  const seen = new Set();
  for (const f of files) {
    const folder = _folderOf(f.rel_path);
    if (seen.has(folder)) continue;
    seen.add(folder);
    out[folder] = folder === '__root' ? accent : FOLDER_PALETTE[paletteIdx++ % FOLDER_PALETTE.length];
  }
  return out;
}

// Read --accent from :root. Canvas can't consume `var()` directly, so this
// bridges the CSS-custom-property accent (user-configurable via settings) into
// a concrete hex the fillStyle decision can use. Falls back to the literal
// `#7c3aed` (the default in base.css) if the var is unset or unparseable.
function _readAccent() {
  try {
    const raw = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim();
    // Only #rgb / #rrggbb — the two forms settings_ui.js's _HEX_COLOR_RE accepts
    // and the two forms _withAlpha/_lighten below can expand. An 8-digit #rrggbbaa
    // would pass a looser test but then no-op through those helpers, so reject it.
    if (raw && /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/.test(raw)) return raw;
  } catch (_e) { /* headless / no DOM — fall through to default */ }
  return '#7c3aed';
}

// Parse #rgb or #rrggbb into a packed 0xRRGGBB int, expanding the short form
// (#abc → #aabbcc). Returns null for anything else. `--accent` can legitimately
// be a 3-digit hex (settings_ui.js's _HEX_COLOR_RE allows it), so both callers
// below must handle it or they'd silently drop the alpha/lighten treatment.
function _hexToInt(hex) {
  let m = /^#([0-9a-fA-F]{3})$/.exec(hex);
  if (m) {
    const s = m[1];
    return parseInt(s[0] + s[0] + s[1] + s[1] + s[2] + s[2], 16);
  }
  m = /^#([0-9a-fA-F]{6})$/.exec(hex);
  return m ? parseInt(m[1], 16) : null;
}

// Convert a #rgb / #rrggbb hex to an `rgba(r,g,b,a)` string. The canvas fillStyle/
// strokeStyle setters accept both forms, but only the rgba form carries an
// alpha — used to dim orphan nodes / weight edges without recomputing a
// separate color per intensity. Falls back to the input unchanged if it
// isn't a recognized hex (defensive — a malformed value shouldn't throw the
// render loop).
function _withAlpha(hex, alpha) {
  const n = _hexToInt(hex);
  if (n === null) return hex;
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${alpha})`;
}

// Lighten a #rgb / #rrggbb hex toward white by mixing ~22% white — used for the
// linked-node stroke so it reads as a brighter shade of the same folder hue
// rather than a separate color. Same defensive fallback as _withAlpha.
function _lighten(hex) {
  const n = _hexToInt(hex);
  if (n === null) return hex;
  const mix = c => Math.round(c + (255 - c) * 0.22);
  return `rgb(${mix((n >> 16) & 255)},${mix((n >> 8) & 255)},${mix(n & 255)})`;
}
