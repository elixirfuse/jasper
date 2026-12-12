/* ═══════════════════════════════════════════════════════
   JASPER UI — colors.js
   Folder + tag coloring and accent helpers for the graph view
   (§12 directory-based coloring + tag coloring).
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

// Distinct palette for tag buckets (§12 tag coloring). Offset hues from
// FOLDER_PALETTE so a user toggling Folder↔Tag mode sees the recolor as a real
// change rather than a near-identical shuffle — and so a note that happens to
// share a folder bucket with its tag bucket doesn't render the same in both
// modes (which would make the toggle feel broken).
const TAG_PALETTE = [
  '#eab308', '#d946ef', '#14b8a6', '#f97316',
  '#6366f1', '#22c55e', '#ef4444', '#0ea5e9',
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

// ── Tag coloring (§12 tag coloring) ──────────────────────────────────────
// A note's primary tag is its FIRST tag, lowercased for grouping — so `#Todo`
// and `#todo` collapse into one bucket (same case-insensitive-collapse rationale
// as hotkey chords in AGENTS.md). A note with no tags returns null, and the
// graph falls back to the folder color for it (so untagged notes still group
// by folder instead of going grey). `tags` is the verbatim Vec<String> from the
// cache (no '#'), already lowercased once here so callers never re-process.
function _primaryTagOf(tags) {
  if (!tags || !tags.length) return null;
  const t = tags[0];
  return typeof t === 'string' && t.length ? t.toLowerCase() : null;
}

// Human-readable label for a tag bucket: '#tag'. The '#​' prefix is added here
// (not stored in the cache) so the legend rows + tooltip read as tags. Mirrors
// _folderLabel's "single source of truth" contract for folder buckets.
function _tagLabel(tag) {
  return '#' + tag;
}

// Assign each distinct tag a stable color, cycling TAG_PALETTE in first-seen
// order over `fileTagsMap` (path -> tags[]). Mirrors _computeFolderColors
// exactly: same Set-based first-seen walk, same null-proto `out` map, same
// "wiped + refilled each rebuild so a renamed/deleted tag can't leave a stale
// color entry behind" contract. Only the primary tag (tags[0]) of each file
// seeds the walk — secondary tags don't get a color bucket, matching the
// "first tag wins" coloring decision in graph.js's _nodeColor.
function _computeTagColors(fileTagsMap, out) {
  let paletteIdx = 0;
  const seen = new Set();
  // fileTagsMap insertion order tracks the path-sorted get_file_tags response,
  // so the palette assignment is stable within a session (same file order →
  // same colors) — the same stability property _computeFolderColors has.
  for (const path in fileTagsMap) {
    const tag = _primaryTagOf(fileTagsMap[path]);
    if (tag === null || seen.has(tag)) continue;
    seen.add(tag);
    out[tag] = TAG_PALETTE[paletteIdx++ % TAG_PALETTE.length];
  }
  return out;
}

// Read --accent from :root. Canvas can't consume `var()` directly, so this
// bridges the CSS-custom-property accent (user-configurable via settings) into
// a concrete hex the fillStyle decision can use. Falls back to the literal
// `#c04a27` (the default in base.css) if the var is unset or unparseable.
function _readAccent() {
  try {
    const raw = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim();
    // Only #rgb / #rrggbb — the two forms settings_ui.js's _HEX_COLOR_RE accepts
    // and the two forms _withAlpha/_lighten below can expand. An 8-digit #rrggbbaa
    // would pass a looser test but then no-op through those helpers, so reject it.
    if (raw && /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/.test(raw)) return raw;
  } catch (_e) { /* headless / no DOM — fall through to default */ }
  return '#c04a27';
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
// Memo for _withAlpha/_lighten. The graph frame loop calls these per edge and
// per node every frame with a handful of distinct (color, alpha) inputs, so
// caching the formatted string skips the regex parse + string build. Cleared
// when it grows past the cap so an accent change can't grow it unbounded.
const _colorMemo = new Map();
const _COLOR_MEMO_CAP = 1024;
function _memoColor(key, compute) {
  let v = _colorMemo.get(key);
  if (v === undefined) {
    if (_colorMemo.size >= _COLOR_MEMO_CAP) _colorMemo.clear();
    v = compute();
    _colorMemo.set(key, v);
  }
  return v;
}

function _withAlpha(hex, alpha) {
  return _memoColor(`a|${hex}|${alpha}`, () => {
    const n = _hexToInt(hex);
    if (n === null) return hex;
    return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${alpha})`;
  });
}

// Lighten a #rgb / #rrggbb hex toward white by mixing ~22% white — used for the
// linked-node stroke so it reads as a brighter shade of the same folder hue
// rather than a separate color. Same defensive fallback as _withAlpha.
function _lighten(hex) {
  return _memoColor(`l|${hex}`, () => {
    const n = _hexToInt(hex);
    if (n === null) return hex;
    const mix = c => Math.round(c + (255 - c) * 0.22);
    return `rgb(${mix((n >> 16) & 255)},${mix((n >> 8) & 255)},${mix(n & 255)})`;
  });
}

// ── Groups (color by query) ──
// Stored per vault as `graph_groups`: [{ query, color }]. The vault file is
// synced input, so entries are type-checked and only #rrggbb colors are used.
function _graphGroups() {
  const raw = typeof state !== 'undefined' && state.vaultConfig && state.vaultConfig.graph_groups;
  return Array.isArray(raw)
    ? raw.filter(g => g && typeof g.query === 'string' && /^#[0-9a-f]{6}$/i.test(g.color))
    : [];
}

function _saveGraphGroups(groups) {
  state.vaultConfig = Object.assign({}, state.vaultConfig, { graph_groups: groups });
  if (!window.__TAURI__) return;
  api.setVaultConfig('graph_groups', groups)
    .then(() => api.saveVaultConfig())
    .catch(err => console.warn('[graph] saving groups failed:', err));
}

// `tag:#x` (nested tags included), `path:x`, or a name/path substring.
function _matchesGraphQuery(query, node) {
  const q = query.trim().toLowerCase();
  if (!q) return false;
  if (q.startsWith('tag:')) {
    const tag = q.slice(4).replace(/^#/, '');
    return !!tag && (node.tags || []).some(t => {
      const have = t.toLowerCase();
      return have === tag || have.startsWith(tag + '/');
    });
  }
  const path = (node.path || '').toLowerCase();
  return path.includes(q.startsWith('path:') ? q.slice(5) : q);
}

function _groupColor(node) {
  const hit = _graphGroups().find(g => _matchesGraphQuery(g.query, node));
  return hit ? hit.color : null;
}

// Settings > Files and links > Excluded files. Mirrors search/exclude.rs.
function _isExcluded(path) {
  const list = typeof state !== 'undefined' && state.vaultConfig && state.vaultConfig.excluded_files;
  if (!Array.isArray(list) || !path) return false;
  return list.some(raw => {
    if (typeof raw !== 'string') return false;
    if (raw.includes('*')) {
      // Split on the stars and find the parts in order: no regex, no backtracking.
      const parts = raw.split('*');
      if (!path.startsWith(parts[0])) return false;
      let at = parts[0].length;
      for (const part of parts.slice(1, -1)) {
        const found = path.indexOf(part, at);
        if (found < 0) return false;
        at = found + part.length;
      }
      const last = parts[parts.length - 1];
      return path.length - last.length >= at && path.endsWith(last);
    }
    const p = raw.replace(/\/+$/, '');
    return !!p && (path === p || path.startsWith(p + '/'));
  });
}
