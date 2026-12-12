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
    this._timer = null;
    // Each notice owns its element: plugins keep it and edit it later
    // (progress text, extra buttons), so it cannot be the shared app toast.
    this.noticeEl = this.messageEl = document.createElement('div');
    this.noticeEl.className = 'notice';
    this.noticeEl.setAttribute('role', 'status');
    this.noticeEl.addEventListener('click', () => this.hide());
    let box = document.querySelector('.notice-container');
    if (!box) {
      box = document.createElement('div');
      box.className = 'notice-container';
      document.body.appendChild(box);
    }
    box.appendChild(this.noticeEl);
    this.setMessage(message);
    if (timeoutMs > 0) this._timer = setTimeout(() => this.hide(), timeoutMs);
  }
  setMessage(message) {
    if (message instanceof Node) this.noticeEl.replaceChildren(message);
    else this.noticeEl.textContent = String(message ?? '');
    return this;
  }
  hide() {
    this.hidden = true;
    clearTimeout(this._timer);
    this.noticeEl.remove();
  }
}
