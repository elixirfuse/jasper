/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/events.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Events ────────────────────────────────────────────────────────────

class Events {
  constructor() {
    this._listeners = {};
  }
  on(name, callback, ctx) {
    (this._listeners[name] ||= []).push({ callback, ctx });
  }
  off(name, callback) {
    const list = this._listeners[name];
    if (!list) return;
    const idx = list.findIndex(e => e.callback === callback);
    if (idx !== -1) list.splice(idx, 1);
  }
  trigger(name, ...args) {
    const list = this._listeners[name];
    if (!list) return;
    for (const e of list.slice()) {
      e.callback.apply(e.ctx, args);
    }
  }
  tryTrigger(evt, ...args) {
    this.trigger(evt, ...args);
  }
}

// ── Notice ─────────────────────────────────────────────────────────────

function Notice(message, timeoutMs) {
  // Simple toast via the existing modals system if available, else console.
  if (typeof window._showNotice === 'function') {
    window._showNotice(message, timeoutMs || 5000);
  } else {
    console.log('[notice]', message);
  }
}
