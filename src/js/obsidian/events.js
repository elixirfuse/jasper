/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/events.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Events ────────────────────────────────────────────────────────────

class Events {
  constructor() {
    this._listeners = Object.create(null);
  }
  on(name, callback, ctx) {
    const ref = { e: this, name, callback, fn: callback, ctx };
    (this._listeners[name] ||= []).push(ref);
    return ref;
  }
  off(name, callback) {
    const list = this._listeners[name];
    if (!list) return;
    const idx = list.findIndex(e => e.callback === callback);
    if (idx !== -1) list.splice(idx, 1);
  }
  offref(ref) {
    if (!ref || !ref.name) return;
    const list = this._listeners[ref.name];
    if (!list) return;
    const next = list.filter(e => e !== ref);
    if (next.length > 0) this._listeners[ref.name] = next;
    else delete this._listeners[ref.name];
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

class Notice {
  constructor(message, timeoutMs = 5000) {
    this.hidden = false;
    this.noticeEl = this.messageEl = document.createElement('div');
    this.noticeEl.className = 'notice-message';
    this.setMessage(message, timeoutMs);
  }
  setMessage(message, timeoutMs = 5000) {
    const text = String(message ?? '');
    this.noticeEl.textContent = text;
    if (typeof window._showNotice === 'function') {
      window._showNotice(text, timeoutMs);
    } else {
      console.log('[notice]', text);
    }
    return this;
  }
  hide() {
    this.hidden = true;
    if (typeof window._hideNotice === 'function') {
      window._hideNotice();
    }
  }
}
