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
    for (const e of list.slice()) this.tryTrigger(e, args);
  }
  // Obsidian's contract: (ref: EventRef, args: unknown[]). One handler that
  // throws must not stop the handlers after it, or the jasper code that
  // called trigger() (a save, a theme switch, a tab change). The error is
  // rethrown on a later tick so it still surfaces as uncaught, with its
  // original stack, instead of being swallowed.
  tryTrigger(ref, args) {
    try {
      ref.fn.apply(ref.ctx, args);
    } catch (err) {
      setTimeout(() => { throw err; }, 0);
    }
  }
}

// ── Tasks ──────────────────────────────────────────────────────────────
// Handed to Workspace 'quit' handlers so they can queue async cleanup. A
// rejected task is logged, never thrown: one plugin's failure must not stop
// the others (or the window) from finishing.
class Tasks {
  constructor() {
    this._promises = [];
  }
  add(callback) {
    if (typeof callback !== 'function') return;
    this.addPromise(Promise.resolve().then(callback));
  }
  addPromise(promise) {
    this._promises.push(Promise.resolve(promise).catch(err => {
      console.error('[obsidian] quit task failed:', err);
    }));
  }
  isEmpty() {
    return this._promises.length === 0;
  }
  promise() {
    return Promise.all(this._promises).then(() => undefined);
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
