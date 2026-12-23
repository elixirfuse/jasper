/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/hotkeys.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Keymap / keyboard utilities ───────────────────────────────────────

const Keymap = {
  // Where a click or key press should open something, for getLeaf(): a
  // PaneType, or false for the current pane.
  isModEvent(evt) {
    if (!evt) return false;
    const mod = evt.metaKey || evt.ctrlKey;
    if (mod && evt.altKey) return evt.shiftKey ? 'window' : 'split';
    return mod || evt.button === 1 ? 'tab' : false;
  },
  isModifier(evt, mod) {
    if (mod === 'Mod') return !!(evt.metaKey || evt.ctrlKey);
    if (mod === 'Ctrl') return evt.ctrlKey;
    if (mod === 'Meta') return evt.metaKey;
    if (mod === 'Alt') return evt.altKey;
    if (mod === 'Shift') return evt.shiftKey;
    return false;
  },
  interpret(evt) {
    let chord = '';
    if (evt.ctrlKey || evt.metaKey) chord += 'Mod+';
    if (evt.altKey) chord += 'Alt+';
    if (evt.shiftKey) chord += 'Shift+';
    chord += evt.key;
    return chord;
  },
  isEventInsideInput(evt) {
    const tag = evt.target?.tagName || '';
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
  },
  getModifiers(evt) {
    return {
      mod: evt.metaKey || evt.ctrlKey,
      ctrl: evt.ctrlKey,
      meta: evt.metaKey,
      alt: evt.altKey,
      shift: evt.shiftKey,
    };
  },
};

class Scope {
  constructor(parent) {
    this._parent = parent;
    this._keys = [];
    this._callbacks = {};
  }
  get keys() {
    return this._keys;
  }
  register(keys, type, callback) {
    const ref = { scope: this, keys, type, callback };
    this._keys.push(ref);
    return ref;
  }
  unregister(eventRef) {
    const idx = this._keys.indexOf(eventRef);
    if (idx !== -1) this._keys.splice(idx, 1);
  }
}
