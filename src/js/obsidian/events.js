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
    // Obsidian's shape: containerEl is the box, messageEl the text inside it.
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'notice';
    this.containerEl.setAttribute('role', 'status');
    this.containerEl.addEventListener('click', () => this.hide());
    this.noticeEl = this.messageEl = document.createElement('div');
    this.messageEl.className = 'notice-message';
    this.containerEl.appendChild(this.messageEl);
    let box = document.querySelector('.notice-container');
    if (!box) {
      box = document.createElement('div');
      box.className = 'notice-container';
      document.body.appendChild(box);
    }
    box.appendChild(this.containerEl);
    this.setMessage(message);
    this.setAutoHide(timeoutMs);
  }
  setMessage(message) {
    if (message instanceof Node) this.messageEl.replaceChildren(message);
    else this.messageEl.textContent = String(message ?? '');
    return this;
  }
  setAutoHide(timeoutMs) {
    clearTimeout(this._timer);
    this._timer = timeoutMs > 0 ? setTimeout(() => this.hide(), timeoutMs) : null;
    return this;
  }
  addButton(text, callback) {
    if (!this.buttonContainerEl) {
      this.buttonContainerEl = document.createElement('div');
      this.buttonContainerEl.className = 'notice-button-container';
      this.containerEl.appendChild(this.buttonContainerEl);
    }
    const btn = document.createElement('button');
    btn.className = 'notice-cta';
    btn.textContent = text;
    btn.addEventListener('click', (evt) => { this.hide(); callback?.(evt); });
    this.buttonContainerEl.appendChild(btn);
    return this;
  }
  hide() {
    this.hidden = true;
    clearTimeout(this._timer);
    this.containerEl.remove();
  }
}
