/* ═══════════════════════════════════════════════════════
   JASPER UI — hotkeys.js
   Canonical hotkey registry, keyboard-event matcher, chord
   parsing/display, and per-vault persistence for `.jasper/
   hotkeys.json` (EH-0016). Pure JS — no Tauri dependency —
   so it tests headless. Loaded before actions.js so the
   matcher is available when bindEvents() wires keydown.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Chord format ────────────────────────────────────────
// Internal canonical chord strings, one or more per command
// (array form mirrors Obsidian, allowing multiple chords per
// command). A chord joins modifiers and a single key with '+':
//   "Mod+N", "Mod+Shift+F", "Mod+Comma"
//
// `Mod` resolves to Cmd on macOS, Ctrl elsewhere at match time
// (via event.metaKey || event.ctrlKey), so the same chord works
// cross-platform. Other modifiers: Shift, Alt. The terminal key
// is the raw KeyboardEvent.key (case-normalized below).

// Default bindings. Seeds the 6 live shortcuts that were previously
// hardcoded in actions.js plus the 4 dead palette stubs this card
// wires up. MUST stay in sync with Rust `hotkeys::DEFAULT_HOTKEYS`
// (src-tauri/src/hotkeys.rs) so a fresh vault's hotkeys.json merges
// cleanly with these.
const DEFAULT_HOTKEYS = {
  'create-new-note':       ['Mod+N'],
  'open-quick-switcher':   ['Mod+O'],
  'open-command-palette':  ['Mod+P'],
  'open-settings':         ['Mod+,'],
  'toggle-reading-view':   ['Mod+E'],
  'close-tab':             ['Mod+W'],
  'search-in-vault':       ['Mod+Shift+F'],
  'toggle-bold':           ['Mod+B'],
  'toggle-italic':         ['Mod+I'],
  'split-right':           [],
  'split-down':            [],
  'close-pane':            ['Mod+Shift+W'],
};

// True if the platform treats Cmd as the primary modifier (macOS).
// navigator.platform is the reliable signal in a webview; fall back to
// the User-Agent for older engines. Kept as a function so tests can
// override by stubbing the platform string.
function _isMac() {
  const p = (navigator && navigator.platform) || '';
  if (p.startsWith('Mac')) return true;
  // Some webviews expose only userAgent.
  const ua = (navigator && navigator.userAgent) || '';
  return /Mac|iPhone|iPad/.test(ua);
}

// ── Chord parsing / display ─────────────────────────────

// Normalize a raw KeyboardEvent.key into the canonical terminal token.
// Letters are lowercased ("N"→"n"); everything else keeps its key name
// ("Comma", "F", "ArrowDown", "/", "[", ...). This is the single place
// terminal-key casing is decided, so matching and capture agree.
function _normalizeKey(key) {
  if (key.length === 1) return key.toLowerCase();
  return key;
}

// Capture a KeyboardEvent into a canonical chord string. Used by the
// Hotkeys settings panel's key-capture rebind input. Returns null for
// bare modifier presses (Shift/Cmd/Ctrl/Alt alone) since those aren't
// complete chords.
function eventToChord(event) {
  const key = _normalizeKey(event.key);
  // Bare modifier press — not a bindable chord. Compare case-insensitively so
  // the check is robust to the browser's exact casing of modifier key names.
  const lower = key.toLowerCase();
  if (lower === 'shift' || lower === 'control' || lower === 'alt' || lower === 'meta') {
    return null;
  }
  const parts = [];
  // Mod = primary platform modifier (Cmd on macOS, Ctrl elsewhere). We
  // record whichever of meta/ctrl fired so the chord round-trips on the
  // platform it was captured on; matchChord accepts either as Mod.
  if (event.metaKey || event.ctrlKey) parts.push('Mod');
  if (event.shiftKey) parts.push('Shift');
  if (event.altKey) parts.push('Alt');
  parts.push(key);
  return parts.join('+');
}

// Render a canonical chord for display. macOS uses ⌘⇧⌥ symbols; other
// platforms use the literal Ctrl/Shift/Alt words. The terminal key keeps
// its canonical spelling except for a few common readability mappings
// (Comma→","). Inverse of eventToChord for the display path only —
// matching never parses this back.
const _MOD_SYM  = { mod: '⌘', ctrl: '⌃', shift: '⇧', alt: '⌥' };
const _MOD_WORD = { mod: 'Ctrl', ctrl: 'Ctrl', shift: 'Shift', alt: 'Alt' };
const _KEY_DISPLAY = {
  Comma: ',', Period: '.', Slash: '/', Backslash: '\\',
  Semicolon: ';', Quote: "'", Backquote: '`',
  Minus: '-', Equal: '=', Space: 'Space', Enter: 'Enter',
  ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→',
  Backspace: '⌫', Delete: '⌦', Tab: '⇥', Escape: 'Esc',
};
function chordToDisplay(chord) {
  if (!chord) return '';
  const isMac = _isMac();
  const modLabel = isMac ? _MOD_SYM : _MOD_WORD;
  const sep = isMac ? '' : '+';
  const out = [];
  // Modifier tokens are matched case-insensitively (see _chordModParts) so
  // display works the same whether the chord came from JS's Title-Case
  // defaults or the Rust backend's lowercase defaults/on-disk overrides.
  const mods = _chordModParts(chord);
  if (mods.includes('mod')) out.push(modLabel.mod);
  if (mods.includes('shift')) out.push(modLabel.shift);
  if (mods.includes('alt')) out.push(modLabel.alt);
  if (mods.includes('ctrl')) out.push(modLabel.ctrl);
  // Terminal key is always last.
  const last = chord.split('+').pop();
  const display = _KEY_DISPLAY[last] || last.toUpperCase();
  out.push(display);
  return out.join(sep);
}

// ── Matching ────────────────────────────────────────────
// A chord's modifier tokens ('Mod'/'Shift'/'Alt'), lowercased, from every
// '+'-separated segment except the last (the terminal key). Matched
// case-insensitively so a chord compares equally regardless of its source's
// casing convention — the JS DEFAULT_HOTKEYS table uses Title-Case, but the
// Rust backend's default/on-disk chords are lowercase, and both flow into
// state.hotkeys via mergeHotkeys().
function _chordModParts(chord) {
  const parts = chord.split('+');
  return parts.slice(0, -1).map(p => p.toLowerCase());
}

// Compare a canonical chord against a KeyboardEvent. Returns true if the
// event's modifier set and terminal key match the chord exactly (a chord
// with no Shift must NOT match a Shift event, and vice versa).
function _chordMatchesEvent(chord, event) {
  const mods = _chordModParts(chord);
  const wantMod = mods.includes('mod');
  const wantShift = mods.includes('shift');
  const wantAlt = mods.includes('alt');
  const wantKey = _normalizeKey(chord.split('+').pop()); // terminal, normalized

  // Modifier set must match exactly. Mod accepts meta OR ctrl (so a chord
  // bound on macOS Cmd also fires on a Windows Ctrl, and vice versa).
  const hasMod = event.metaKey || event.ctrlKey;
  if (wantMod !== hasMod) return false;
  if (wantShift !== event.shiftKey) return false;
  if (wantAlt !== event.altKey) return false;
  return _normalizeKey(event.key) === wantKey;
}

// Find the command whose chord matches a KeyboardEvent, or null. Iterates
// the active registry; first match wins (deterministic given insertion
// order). This is the single keyboard-event matcher that replaces the
// previously-hardcoded if-chain in actions.js.
function matchChord(event) {
  const hk = state.hotkeys;
  if (!hk) return null;
  for (const commandId of Object.keys(hk)) {
    const chords = hk[commandId] || [];
    for (const c of chords) {
      if (_chordMatchesEvent(c, event)) return commandId;
    }
  }
  return null;
}

// ── Input guard ─────────────────────────────────────────
// True if a keydown originates from a text-input surface where bare keys
// should type, not trigger commands. Chords holding `Mod` bypass this
// (⌘P should fire even from a search box), matching Obsidian.
function _isTextInput(target) {
  if (!target) return false;
  const tag = (target.tagName || '').toUpperCase();
  if (tag === 'INPUT') {
    const t = (target.type || '').toLowerCase();
    // Checkboxes/ranges/etc. are not free-text inputs.
    return ['text', 'search', 'url', 'email', 'password', 'tel', 'number'].includes(t);
  }
  if (tag === 'TEXTAREA') return true;
  if (target.isContentEditable) return true;
  return false;
}

// Wrap matchChord with the input guard. Returns the command id to run, or
// null. This is what the global keydown handler calls.
function dispatchCommand(event) {
  const modHeld = event.metaKey || event.ctrlKey;
  if (_isTextInput(event.target) && !modHeld) return null;
  return matchChord(event);
}

// ── Registry mutation ───────────────────────────────────
// Seed state.hotkeys from DEFAULT_HOTKEYS (called once at startup, before
// any vault is open so global keybindings work even on the no-vault screen).
function initHotkeys() {
  if (!state.hotkeys) state.hotkeys = {};
  for (const id of Object.keys(DEFAULT_HOTKEYS)) {
    state.hotkeys[id] = DEFAULT_HOTKEYS[id].slice();
  }
}

// Merge a per-vault override map from .jasper/hotkeys.json on top of
// DEFAULT_HOTKEYS (override wins; unknown command ids pass through so
// future/disabled commands survive a round-trip). Called after a vault
// opens (loadHotkeys) and on hot-reload (vault://hotkeys-changed).
function mergeHotkeys(overrides) {
  const merged = {};
  for (const id of Object.keys(DEFAULT_HOTKEYS)) {
    merged[id] = DEFAULT_HOTKEYS[id].slice();
  }
  if (overrides && typeof overrides === 'object') {
    for (const id of Object.keys(overrides)) {
      if (id === '__proto__' || id === 'constructor' || id === 'prototype') continue;
      const v = overrides[id];
      // Normalize to an array of non-empty strings; skip malformed.
      if (Array.isArray(v)) {
        const chords = v.filter(c => typeof c === 'string' && c.length > 0);
        if (chords.length) merged[id] = chords;
      } else if (typeof v === 'string' && v.length > 0) {
        // Tolerate the single-string shape too.
        merged[id] = [v];
      }
      // An empty array explicitly *clears* a binding (matches Obsidian).
      if (Array.isArray(v) && v.length === 0) {
        delete merged[id];
      }
    }
  }
  state.hotkeys = merged;
}

// Set one command's chords in the active registry and schedule a debounced
// flush. No-op outside the Tauri runtime (headless tests mutate state.hotkeys
// directly and assert on the stubbed save_hotkeys call).
//
// An empty array is kept as a *present* entry (not deleted) rather than
// removing the key: deleting it would make "explicitly unbound" and "never
// customized" indistinguishable once sent to the backend, and the unbind
// would silently revert to the default on the next reload (the backend's
// `save()`/`load()` round-trip an explicit empty array, but can't preserve a
// key that was never there to begin with).
function setHotkey(commandId, chords) {
  if (!state.hotkeys) initHotkeys();
  const next = (chords || []).slice();
  // A chord can only belong to one command at a time. If any of the new
  // chords is already bound to a different command, clear it there first —
  // otherwise both commands would show the same chord while only one (by
  // Object.keys insertion order) actually fires, silently orphaning the other.
  if (next.length) {
    for (const otherId of Object.keys(state.hotkeys)) {
      if (otherId === commandId) continue;
      const otherChords = state.hotkeys[otherId] || [];
      const remaining = otherChords.filter(c => !next.includes(c));
      if (remaining.length !== otherChords.length) {
        state.hotkeys[otherId] = remaining;
      }
    }
  }
  state.hotkeys[commandId] = next;
  _requestSaveHotkeys();
}

// Restore one command to its default chord(s).
function resetHotkey(commandId) {
  const def = DEFAULT_HOTKEYS[commandId];
  if (def) setHotkey(commandId, def.slice());
}

// Restore every command to its default.
function resetAllHotkeys() {
  state.hotkeys = {};
  for (const id of Object.keys(DEFAULT_HOTKEYS)) {
    state.hotkeys[id] = DEFAULT_HOTKEYS[id].slice();
  }
  _requestSaveHotkeys();
}

// ── Persistence ─────────────────────────────────────────
// Load per-vault hotkeys from the backend (merging over defaults) after a
// vault opens. No-op outside the Tauri runtime. Non-fatal on error: the
// defaults stay in place so keybindings keep working.
async function loadHotkeys() {
  if (!window.__TAURI__) return;
  try {
    const map = await api.getHotkeys();
    mergeHotkeys(map);
  } catch (err) {
    console.warn('[hotkeys] getHotkeys failed, using defaults:', err);
  }
}

// Debounced flush to .jasper/hotkeys.json via the save_hotkeys command.
// Mirrors the requestSaveVaultConfig pattern (1s trailing debounce) so a
// burst of rebinds coalesces into one atomic write. Skipped silently
// outside the Tauri runtime or when no vault is open.
const HOTKEYS_SAVE_DEBOUNCE_MS = 1000;
let _hotkeysSaveTimer = null;
function _requestSaveHotkeys() {
  if (!window.__TAURI__) return;
  clearTimeout(_hotkeysSaveTimer);
  _hotkeysSaveTimer = setTimeout(_flushHotkeysToBackend, HOTKEYS_SAVE_DEBOUNCE_MS);
}

// Actually perform the set+save round trip. Shared by the debounce timer and
// flushHotkeysNow() (an immediate, synchronous-with-respect-to-call-order
// flush used before switching to a different vault).
function _flushHotkeysToBackend() {
  // Update Rust's in-memory map first (immediate consistency), then flush.
  api.setHotkeys(state.hotkeys).catch(err => {
    console.warn('[hotkeys] setHotkeys failed:', err);
  });
  api.saveHotkeys().catch(err => {
    console.warn('[hotkeys] saveHotkeys failed:', err);
  });
}

// Immediately flush any pending debounced hotkeys save against the
// CURRENTLY active vault, cancelling the timer. Call this before switching to
// a different vault (e.g. `cli://open-vault`) — otherwise a rebind made in
// the outgoing vault's debounce window fires only after the switch, when
// Rust's vault_root/active_hotkeys already point at the new vault, silently
// losing the rebind (or misdirecting the save at the wrong vault).
function flushHotkeysNow() {
  if (!window.__TAURI__) return;
  if (_hotkeysSaveTimer === null) return;
  clearTimeout(_hotkeysSaveTimer);
  _hotkeysSaveTimer = null;
  _flushHotkeysToBackend();
}
