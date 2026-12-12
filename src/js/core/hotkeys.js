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

// Default bindings. The authoritative table lives in Rust
// (`hotkeys::default_hotkeys()`); initHotkeys() fetches it at startup via
// api.getDefaultHotkeys() and overwrites this object, so there is no longer a
// hand-maintained JS copy that can drift from the backend. This literal is only
// an emergency fallback for the pre-fetch window and non-Tauri contexts
// (headless): the three most essential globals, in the backend's lowercase
// chord convention (matching/display are case-insensitive).
let DEFAULT_HOTKEYS = {
  'create-new-note':      ['mod+n'],
  'open-quick-switcher':  ['mod+o'],
  'open-command-palette': ['mod+p'],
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
  // '+' is the chord separator, so a literal '+' terminal key can't round-trip
  // ("Mod++".split('+') loses the terminal). Reject it at capture rather than
  // storing an un-matchable chord — the user can bind '=' (same physical key).
  if (key === '+') {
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

// ── Plugin command hotkeys ──────────────────────────────
// A plugin's `command.hotkeys` defaults are read live and never copied into
// state.hotkeys, so they are not persisted and vanish with the plugin. A user
// override in state.hotkeys (including [] = unbound) replaces them.
function _obsidianHotkeyToChord(hk) {
  const key = typeof hk?.key === 'string' ? hk.key : '';
  if (!key || key === '+') return null;
  const mods = (Array.isArray(hk.modifiers) ? hk.modifiers : []).map(m => String(m).toLowerCase());
  const parts = [];
  if (mods.some(m => m === 'mod' || m === 'ctrl' || m === 'meta')) parts.push('Mod');
  if (mods.includes('shift')) parts.push('Shift');
  if (mods.includes('alt')) parts.push('Alt');
  parts.push(key);
  return parts.join('+');
}

function effectiveChords(commandId) {
  if (state.hotkeys && Object.prototype.hasOwnProperty.call(state.hotkeys, commandId)) {
    return state.hotkeys[commandId] || [];
  }
  const cmd = window._pluginCommands?.get(commandId);
  return Array.isArray(cmd?.hotkeys) ? cmd.hotkeys.map(_obsidianHotkeyToChord).filter(Boolean) : [];
}

// Consulted after matchChord, so a built-in or user binding always wins over a
// plugin default. Unavailable commands leave the key event alone.
function _matchPluginDefault(event) {
  for (const id of window._pluginCommands?.keys() || []) {
    if (state.hotkeys && Object.prototype.hasOwnProperty.call(state.hotkeys, id)) continue;
    if (!effectiveChords(id).some(c => _chordMatchesEvent(c, event))) continue;
    if (window.__pluginApp?.commands?.isCommandAvailable?.(id) === false) continue;
    return id;
  }
  return null;
}

// Wrap matchChord with the input guard. Returns the command id to run, or
// null. This is what the global keydown handler calls.
function dispatchCommand(event) {
  const modHeld = event.metaKey || event.ctrlKey;
  if (_isTextInput(event.target) && !modHeld) return null;
  return matchChord(event) || _matchPluginDefault(event);
}

// ── Registry mutation ───────────────────────────────────
// Copy the current DEFAULT_HOTKEYS table into state.hotkeys. Synchronous so the
// non-async callers (setHotkey, resetAllHotkeys) can use it.
function _seedHotkeysFromDefaults() {
  // Object.create(null): the merged map is populated from a hand-editable,
  // synced .jasper/hotkeys.json. A "__proto__" key is already filtered in
  // mergeHotkeys (line ~229), but a null-prototype object eliminates the
  // entire prototype-pollution class at the root — mirrors graph.js's
  // fileTags/folderColors maps (graph.js:153,292). Both layers stay.
  if (!state.hotkeys) state.hotkeys = Object.create(null);
  for (const id of Object.keys(DEFAULT_HOTKEYS)) {
    state.hotkeys[id] = DEFAULT_HOTKEYS[id].slice();
  }
}

// Seed state.hotkeys at startup, before any vault is open so global keybindings
// work even on the no-vault screen. Fetches the authoritative default map from
// Rust (single source of truth) and replaces the fallback DEFAULT_HOTKEYS with
// it; on failure (non-Tauri / headless) the emergency fallback stays. Async —
// callers must await so the full default set is in place before first render.
async function initHotkeys() {
  if (window.__TAURI__) {
    try {
      const defs = await api.getDefaultHotkeys();
      if (defs && typeof defs === 'object' && Object.keys(defs).length) {
        DEFAULT_HOTKEYS = defs;
      }
    } catch (err) {
      console.warn('[hotkeys] getDefaultHotkeys failed, using fallback:', err);
    }
  }
  _seedHotkeysFromDefaults();
}

// Merge a per-vault override map from .jasper/hotkeys.json on top of
// DEFAULT_HOTKEYS (override wins; unknown command ids pass through so
// future/disabled commands survive a round-trip). Called after a vault
// opens (loadHotkeys) and on hot-reload (vault://hotkeys-changed).
function mergeHotkeys(overrides) {
  // Object.create(null): null-prototype so a "__proto__" key from a synced
  // .jasper/hotkeys.json stores as a plain key, not a prototype rewire.
  // Defense-in-depth alongside the explicit __proto__/constructor/prototype
  // filter below (which also handles the delete-on-empty-array case).
  const merged = Object.create(null);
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
      // An empty array explicitly *clears* a binding (matches Obsidian). It
      // stays in the map: dropping it would lose the unbind on the next save.
      if (Array.isArray(v) && v.length === 0) {
        merged[id] = [];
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
  if (!state.hotkeys) _seedHotkeysFromDefaults();
  const next = (chords || []).slice();
  // A chord can only belong to one command at a time. If any of the new
  // chords is already bound to a different command, clear it there first —
  // otherwise both commands would show the same chord while only one (by
  // Object.keys insertion order) actually fires, silently orphaning the other.
  for (const otherId of _stripChordFromOthers(commandId, next)) {
    _pendingHotkeyEdits[otherId] = state.hotkeys[otherId].slice();
  }
  state.hotkeys[commandId] = next;
  _pendingHotkeyEdits[commandId] = next.slice();
  _requestSaveHotkeys();
}

// Remove `chords` from every command other than `commandId`. Returns the ids
// that lost a chord. Compare case-insensitively: defaults come from Rust in
// lowercase ("mod+n") while user-captured chords are Title-Case ("Mod+N"), and
// the matcher treats them as equal — so the conflict check must too, or the
// same chord in two cases would evade dedup and silently double-bind.
function _stripChordFromOthers(commandId, chords) {
  const changed = [];
  if (!chords.length) return changed;
  const lower = chords.map(c => c.toLowerCase());
  for (const otherId of Object.keys(state.hotkeys)) {
    if (otherId === commandId) continue;
    const otherChords = state.hotkeys[otherId] || [];
    const remaining = otherChords.filter(c => !lower.includes(c.toLowerCase()));
    if (remaining.length !== otherChords.length) {
      state.hotkeys[otherId] = remaining;
      changed.push(otherId);
    }
  }
  return changed;
}

// Rebinds made since the last flush (command id -> chords). The UI holds the
// only copy of these until the debounced flush sends the map to Rust, so a
// hotkeys.json hot-reload inside that window must re-apply them, or the flush
// persists the reverted map. Cleared when a flush is dispatched / vault opens.
let _pendingHotkeyEdits = Object.create(null);

// vault://hotkeys-changed handler body: adopt the disk map, then re-apply
// unsaved local rebinds on top (local wins per command, chord conflicts are
// resolved in favor of the local rebind).
function _applyHotkeysReload(diskMap) {
  mergeHotkeys(diskMap);
  for (const id of Object.keys(_pendingHotkeyEdits)) {
    if (_pendingHotkeyEdits[id] === null) {
      delete state.hotkeys[id];
      continue;
    }
    const chords = _pendingHotkeyEdits[id].slice();
    _stripChordFromOthers(id, chords);
    state.hotkeys[id] = chords;
  }
}

// Restore one command to its default chord(s).
function resetHotkey(commandId) {
  const def = DEFAULT_HOTKEYS[commandId];
  if (def) {
    setHotkey(commandId, def.slice());
    return;
  }
  // No Jasper default (plugin or unbound command): drop the override so a
  // plugin's own default applies again.
  if (!state.hotkeys) return;
  delete state.hotkeys[commandId];
  _pendingHotkeyEdits[commandId] = null;
  _requestSaveHotkeys();
}

// Restore every command to its default.
function resetAllHotkeys() {
  state.hotkeys = Object.create(null);
  _seedHotkeysFromDefaults();
  _pendingHotkeyEdits = Object.create(null);
  for (const id of Object.keys(state.hotkeys)) {
    _pendingHotkeyEdits[id] = state.hotkeys[id].slice();
  }
  _requestSaveHotkeys();
}

// ── Persistence ─────────────────────────────────────────
// Load per-vault hotkeys from the backend (merging over defaults) after a
// vault opens. No-op outside the Tauri runtime. Non-fatal on error: the
// defaults stay in place so keybindings keep working.
async function loadHotkeys() {
  if (!window.__TAURI__) return;
  _pendingHotkeyEdits = Object.create(null); // edits belonged to the old vault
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
// Returns a promise resolving when both round trips settle, so callers that
// must not lose the write (vault switch, app quit) can await it. Both invokes
// are dispatched in the same tick (unchanged fire order); only awaitability is
// added.
function _flushHotkeysToBackend() {
  // The map sent below carries every pending rebind, so they are no longer
  // only in the UI. (A failed save is already only logged, unchanged.)
  _pendingHotkeyEdits = Object.create(null);
  // Update Rust's in-memory map first (immediate consistency), then flush.
  return Promise.all([
    api.setHotkeys(state.hotkeys).catch(err => {
      console.warn('[hotkeys] setHotkeys failed:', err);
    }),
    api.saveHotkeys().catch(err => {
      console.warn('[hotkeys] saveHotkeys failed:', err);
    }),
  ]);
}

// Immediately flush any pending debounced hotkeys save against the
// CURRENTLY active vault, cancelling the timer. Call this before switching to
// a different vault (e.g. `cli://open-vault`) — otherwise a rebind made in
// the outgoing vault's debounce window fires only after the switch, when
// Rust's vault_root/active_hotkeys already point at the new vault, silently
// losing the rebind (or misdirecting the save at the wrong vault).
function flushHotkeysNow() {
  if (!window.__TAURI__) return Promise.resolve();
  if (_hotkeysSaveTimer === null) return Promise.resolve();
  clearTimeout(_hotkeysSaveTimer);
  _hotkeysSaveTimer = null;
  return _flushHotkeysToBackend();
}
