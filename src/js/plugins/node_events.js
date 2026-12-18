/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_events.js
   Pure-JS Node `events` polyfill for plugins: the EventEmitter class plus
   Node's module-level statics (once, on, setMaxListeners, ...). Zero IPC.
   Exposed as window.__jasperNodeEvents; node_polyfills.js (loaded after
   this file) maps require('events') to it.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  // `require('events')` returns this class itself, so Node's module-level
  // functions are statics on it (Claudian patches `events.setMaxListeners`
  // at eval and failed while it was missing).
  let _defaultMaxListeners = 10;

  class EventEmitter {
    constructor() {
      this._events = Object.create(null);
      this._maxListeners = undefined;
    }
    setMaxListeners(n) { this._maxListeners = n; return this; }
    getMaxListeners() { return this._maxListeners === undefined ? _defaultMaxListeners : this._maxListeners; }
    on(ev, fn) {
      if (typeof fn !== 'function') return this;
      (this._events[ev] ||= []).push(fn);
      return this;
    }
    addListener(ev, fn) { return this.on(ev, fn); }
    prependListener(ev, fn) {
      if (typeof fn !== 'function') return this;
      (this._events[ev] ||= []).unshift(fn);
      return this;
    }
    once(ev, fn) {
      if (typeof fn !== 'function') return this;
      const wrap = (...args) => {
        this.off(ev, wrap);
        fn.apply(this, args);
      };
      wrap._listener = fn;
      return this.on(ev, wrap);
    }
    off(ev, fn) {
      const list = this._events[ev];
      if (!list) return this;
      this._events[ev] = list.filter(f => f !== fn && f._listener !== fn);
      return this;
    }
    removeListener(ev, fn) { return this.off(ev, fn); }
    removeAllListeners(ev) {
      if (ev === undefined) this._events = Object.create(null);
      else delete this._events[ev];
      return this;
    }
    emit(ev, ...args) {
      const list = this._events[ev];
      if (!list || !list.length) return false;
      for (const fn of list.slice()) fn.apply(this, args);
      return true;
    }
    listeners(ev) { return (this._events[ev] || []).slice(); }
    listenerCount(ev) { return (this._events[ev] || []).length; }
    eventNames() { return Object.keys(this._events); }
  }
  EventEmitter.EventEmitter = EventEmitter;

  const _isEmitter = t => t instanceof EventEmitter;
  const _isEventTarget = t => !!t && typeof t.addEventListener === 'function'
    && typeof t.removeEventListener === 'function';
  function _checkMax(n) {
    if (typeof n !== 'number' || n < 0 || Number.isNaN(n)) {
      throw new RangeError(`The value of "n" is out of range. It must be a non-negative number. Received ${n}`);
    }
  }
  // Subscribe to `name` on an EventEmitter or a DOM EventTarget; returns the
  // unsubscribe function. DOM listeners get the event object as one argument.
  function _listen(target, name, fn) {
    if (_isEmitter(target)) {
      target.on(name, fn);
      return () => target.off(name, fn);
    }
    if (_isEventTarget(target)) {
      const h = ev => fn(ev);
      target.addEventListener(name, h);
      return () => target.removeEventListener(name, h);
    }
    throw new TypeError('The "emitter" argument must be an EventEmitter or EventTarget');
  }
  function _abortError(signal) {
    const err = new Error('The operation was aborted');
    err.name = 'AbortError';
    err.code = 'ABORT_ERR';
    err.cause = signal?.reason;
    return err;
  }

  Object.defineProperty(EventEmitter, 'defaultMaxListeners', {
    enumerable: true,
    get() { return _defaultMaxListeners; },
    set(n) { _checkMax(n); _defaultMaxListeners = n; },
  });
  EventEmitter.captureRejections = false;
  EventEmitter.captureRejectionSymbol = Symbol.for('nodejs.rejection');
  EventEmitter.errorMonitor = Symbol('events.errorMonitor');

  // Node: with no targets it sets the default; EventTargets (AbortSignal)
  // carry no limit here, so they are accepted and ignored.
  EventEmitter.setMaxListeners = function setMaxListeners(n = _defaultMaxListeners, ...targets) {
    _checkMax(n);
    if (targets.length === 0) { _defaultMaxListeners = n; return; }
    for (const t of targets) {
      if (_isEmitter(t)) t.setMaxListeners(n);
      else if (!_isEventTarget(t)) throw new TypeError('The "eventTargets" argument must be an EventEmitter or EventTarget');
    }
  };
  EventEmitter.getMaxListeners = function getMaxListeners(target) {
    if (_isEmitter(target)) return target.getMaxListeners();
    if (_isEventTarget(target)) return _defaultMaxListeners;
    throw new TypeError('The "emitter" argument must be an EventEmitter or EventTarget');
  };
  // A DOM EventTarget cannot list its listeners, so it reports none.
  EventEmitter.getEventListeners = function getEventListeners(target, name) {
    if (_isEmitter(target)) return target.listeners(name);
    if (_isEventTarget(target)) return [];
    throw new TypeError('The "emitter" argument must be an EventEmitter or EventTarget');
  };
  EventEmitter.listenerCount = function listenerCount(emitter, name) {
    return emitter.listenerCount(name);
  };
  EventEmitter.addAbortListener = function addAbortListener(signal, listener) {
    if (signal.aborted) {
      queueMicrotask(() => listener());
      return { [Symbol.dispose || Symbol.for('Symbol.dispose')]() {} };
    }
    signal.addEventListener('abort', listener, { once: true });
    return { [Symbol.dispose || Symbol.for('Symbol.dispose')]() { signal.removeEventListener('abort', listener); } };
  };

  // Resolves with the arguments of the next `name` event; an 'error' event
  // (on an EventEmitter) or an abort rejects instead.
  EventEmitter.once = function once(emitter, name, options = {}) {
    const signal = options.signal;
    return new Promise((resolve, reject) => {
      if (signal?.aborted) { reject(_abortError(signal)); return; }
      const cleanups = [];
      const done = () => cleanups.forEach(c => c());
      cleanups.push(_listen(emitter, name, (...args) => { done(); resolve(args); }));
      if (name !== 'error' && _isEmitter(emitter)) {
        cleanups.push(_listen(emitter, 'error', err => { done(); reject(err); }));
      }
      if (signal) {
        const onAbort = () => { done(); reject(_abortError(signal)); };
        signal.addEventListener('abort', onAbort, { once: true });
        cleanups.push(() => signal.removeEventListener('abort', onAbort));
      }
    });
  };

  // Async iterator over every `name` event's argument array.
  EventEmitter.on = function on(emitter, name, options = {}) {
    const signal = options.signal;
    if (signal?.aborted) throw _abortError(signal);
    const queue = [];
    const waiting = [];
    let error = null;
    let finished = false;
    const cleanups = [];
    const finish = () => { finished = true; cleanups.forEach(c => c()); cleanups.length = 0; };
    // The error goes to one waiter only; later reads see the iterator done.
    const flushWaiting = () => {
      while (waiting.length) {
        const w = waiting.shift();
        if (error) { w.reject(error); error = null; }
        else w.resolve({ value: undefined, done: true });
      }
    };
    cleanups.push(_listen(emitter, name, (...args) => {
      const w = waiting.shift();
      if (w) w.resolve({ value: args, done: false });
      else queue.push(args);
    }));
    if (name !== 'error' && _isEmitter(emitter)) {
      cleanups.push(_listen(emitter, 'error', err => { error = err; finish(); flushWaiting(); }));
    }
    if (signal) {
      const onAbort = () => { error = _abortError(signal); finish(); flushWaiting(); };
      signal.addEventListener('abort', onAbort, { once: true });
      cleanups.push(() => signal.removeEventListener('abort', onAbort));
    }
    return {
      next() {
        if (queue.length) return Promise.resolve({ value: queue.shift(), done: false });
        if (error) { const e = error; error = null; return Promise.reject(e); }
        if (finished) return Promise.resolve({ value: undefined, done: true });
        return new Promise((resolve, reject) => waiting.push({ resolve, reject }));
      },
      return() {
        finish();
        flushWaiting();
        return Promise.resolve({ value: undefined, done: true });
      },
      throw(err) {
        error = err;
        finish();
        flushWaiting();
        return Promise.reject(err);
      },
      [Symbol.asyncIterator]() { return this; },
    };
  };

  window.__jasperNodeEvents = EventEmitter;
})();
