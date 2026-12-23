/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_stream.js
   Pure-JS Node `stream` polyfill (zero IPC, zero OS access).
   Built on window.__jasperNodeEvents (EventEmitter) and Buffer.
   Exposes window.__jasperNodeStream (frozen).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const EventEmitter = window.__jasperNodeEvents;

  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _toChunk(chunk, encoding) {
    if (chunk === null || chunk === undefined) return chunk;
    const Buf = _getBuffer();
    if (typeof chunk === 'string') {
      return encoding && Buf.from ? Buf.from(chunk, encoding) : chunk;
    }
    if (chunk instanceof Uint8Array) return chunk;
    if (ArrayBuffer.isView(chunk)) {
      return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    }
    if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
    return chunk;
  }

  // Bytes to text across chunk borders, for setEncoding: a chunk can end in the
  // middle of a character or of a base64 group, so the rest waits for the next.
  function _makeDecoder(encoding) {
    const name = String(encoding || 'utf8').toLowerCase();
    const Buf = _getBuffer();
    const bytesOf = (c) => (c instanceof Uint8Array ? c : Buf.from(String(c), 'utf8'));
    const viaTextDecoder = (label) => {
      const d = new TextDecoder(label);
      return { write: (c) => d.decode(bytesOf(c), { stream: true }), end: () => d.decode() };
    };
    switch (name) {
      case 'utf8': case 'utf-8': {
        const d = viaTextDecoder('utf-8');
        return { write: (c) => (typeof c === 'string' ? c : d.write(c)), end: d.end };
      }
      case 'utf16le': case 'utf-16le': case 'ucs2': case 'ucs-2':
        return viaTextDecoder('utf-16le');
      case 'base64': case 'base64url': {
        let rest = Buf.alloc(0);
        return {
          write(c) {
            const all = Buf.concat([rest, bytesOf(c)]);
            const whole = all.length - (all.length % 3);
            rest = Buf.from(all.subarray(whole));
            return all.toString(name, 0, whole);
          },
          end() {
            const out = rest.toString(name);
            rest = Buf.alloc(0);
            return out;
          },
        };
      }
      case 'hex': case 'latin1': case 'binary': case 'ascii':
        return { write: (c) => Buf.from(bytesOf(c)).toString(name), end: () => '' };
      default: {
        const err = new TypeError(`Unknown encoding: ${encoding}`);
        err.code = 'ERR_UNKNOWN_ENCODING';
        throw err;
      }
    }
  }

  // Libraries written before classes run the constructor on their own object
  // (`Transform.call(this, opts)` + util.inherits), or leave out `new`. A class
  // refuses both, so the exported constructor is a proxy that runs `init`.
  function _callable(Class, init) {
    const exported = new Proxy(Class, {
      apply(_target, self, args) {
        if (!(self instanceof Class)) return new exported(...args);
        init(self, ...args);
        return undefined;
      },
    });
    Class.prototype.constructor = exported;
    return exported;
  }

  function _emitClose(stream) {
    if (stream.closed) return;
    stream.closed = true;
    stream.emit('close');
  }

  function _destroyedError() {
    const err = new Error('Cannot call write after a stream was destroyed');
    err.code = 'ERR_STREAM_DESTROYED';
    return err;
  }

  // Both kinds of destroy() end here: 'error' if there is one, then 'close'.
  function _runDestroy(stream, err) {
    if (err) stream.errored = err;
    stream._destroy(err || null, (e) => {
      queueMicrotask(() => {
        if (e) {
          stream.errored = e;
          stream.emit('error', e);
        }
        _emitClose(stream);
      });
    });
  }

  // Internal state sits in `_readableState` / `_writableState`, as in Node, so
  // a subclass can keep its own `this._buffer` or `this._queue`.
  const Stream = _callable(class Stream extends EventEmitter {
    pipe(dest, options) {
      const source = this;
      const end = !options || options.end !== false;

      function ondata(chunk) {
        if (!dest.writable) detach();
        else if (dest.write(chunk) === false && source.pause) source.pause();
      }
      function ondrain() {
        if (source.readable && source.resume) source.resume();
      }
      function onend() {
        if (end && !dest.destroyed && typeof dest.end === 'function') dest.end();
        cleanup();
      }
      // The destination is gone. With no other reader the source stops, or one
      // with a read() would be pulled, and thrown away, for ever.
      function detach() {
        cleanup();
        if (source.listenerCount('data') === 0 && source.pause) source.pause();
      }
      function cleanup() {
        source.removeListener('data', ondata);
        source.removeListener('end', onend);
        source.removeListener('close', cleanup);
        if (typeof dest.removeListener === 'function') {
          dest.removeListener('drain', ondrain);
          dest.removeListener('close', detach);
        }
      }

      source.on('data', ondata);
      source.on('end', onend);
      source.on('close', cleanup);
      if (typeof dest.on === 'function') {
        dest.on('drain', ondrain);
        dest.on('close', detach);
      }
      if (typeof dest.emit === 'function') dest.emit('pipe', source);
      if (typeof source.resume === 'function') source.resume();
      return dest;
    }
  }, (self) => EventEmitter.call(self));

  const HIGH_WATER_BYTES = 16 * 1024;
  const HIGH_WATER_OBJECTS = 16;

  function _initReadable(self, options) {
    const objectMode = !!(options && options.objectMode);
    self.readable = true;
    self.readableEnded = false;
    self.destroyed = false;
    self.closed = false;
    self.errored = null;
    self._readableState = {
      objectMode,
      highWaterMark: (options && options.highWaterMark) || (objectMode ? HIGH_WATER_OBJECTS : HIGH_WATER_BYTES),
      decoder: null,
      buffer: [],
      length: 0,         // of `buffer`: items in object mode, else bytes or characters
      ended: false,      // push(null) was called; `readableEnded` is after 'end'
      endQueued: false,
      flowing: false,
      paused: false,
      reading: false,    // _read() was called and has not pushed anything yet
      pulling: false,    // inside a _read() call
      draining: false,
      nudged: false,
      retrying: false,
      readFn: (options && typeof options.read === 'function') ? options.read : null,
      destroyFn: (options && typeof options.destroy === 'function') ? options.destroy : null,
    };
    if (options && options.encoding) self.setEncoding(options.encoding);
  }

  // ── Reading ──────────────────────────────────────────────────────────────
  // Plain functions, not methods: a subclass is free to have its own `_fill`
  // or `_take`, and Transform's `_flush` means something else.

  // An empty chunk means "nothing right now". Asking again at once would spin
  // for ever on a read() that keeps saying it, so the next try is a timer.
  function _retryLater(stream) {
    const st = stream._readableState;
    if (!st.reading || st.retrying) return;
    st.retrying = true;
    setTimeout(() => {
      st.retrying = false;
      if (!st.reading || stream.destroyed) return;
      st.reading = false;
      if (st.flowing) _drain(stream);
      else if (stream.listenerCount('readable') > 0) _nudge(stream);
    }, 0);
  }

  // Append to the buffer. A decoder may give nothing for a chunk yet.
  function _hold(stream, val) {
    const st = stream._readableState;
    if (!st.objectMode) {
      if (val === undefined || val === null) return;
      if ((typeof val === 'string' || val instanceof Uint8Array) && val.length === 0) return;
    }
    st.buffer.push(val);
    st.length += st.objectMode ? 1 : (val.length || 0);
  }

  function _take(stream) {
    const st = stream._readableState;
    const val = st.buffer.shift();
    st.length -= st.objectMode ? 1 : (val.length || 0);
    return val;
  }

  // Something was pushed. The reader whose own call is running _read() looks
  // at the buffer itself; an event there would call it again, nested.
  function _announce(stream) {
    const st = stream._readableState;
    if (st.flowing) _drain(stream);
    else if (!st.pulling) stream.emit('readable');
  }

  // Ask the source for more, unless it still owes an answer. `reading` stays
  // set until push(), so an async _read() is not called twice for one chunk.
  function _pull(stream, n) {
    const st = stream._readableState;
    if (st.reading || st.ended || stream.destroyed) return;
    st.reading = true;
    st.pulling = true;
    try { stream._read(Math.max(n || 0, st.highWaterMark)); }
    catch (err) { stream.destroy(err); }
    finally { st.pulling = false; }
  }

  // Pull until there is a chunk, the end, or an answer to wait for.
  function _fill(stream, n) {
    const st = stream._readableState;
    while (st.buffer.length === 0 && !st.ended && !st.reading && !stream.destroyed) _pull(stream, n);
  }

  // Keep 'readable' coming for a reader that takes one chunk per event.
  function _nudge(stream) {
    const st = stream._readableState;
    if (st.nudged) return;
    st.nudged = true;
    queueMicrotask(() => {
      st.nudged = false;
      if (st.flowing) return;
      _fill(stream);
      if (stream.destroyed || st.endQueued) return;
      if (st.buffer.length > 0 || st.ended) stream.emit('readable');
    });
  }

  function _drain(stream) {
    const st = stream._readableState;
    if (st.draining) return;
    st.draining = true;
    queueMicrotask(() => {
      try {
        while (st.flowing && !stream.destroyed) {
          if (st.buffer.length > 0) stream.emit('data', _take(stream));
          else if (st.ended) { _emitEnd(stream); return; }
          else if (st.reading) return; // push() starts the next round
          else _pull(stream);
        }
      } finally {
        st.draining = false;
      }
    });
  }

  // Always after the call that found the end has returned, so a listener
  // added right after it still hears about it.
  function _queueEnd(stream) {
    const st = stream._readableState;
    if (st.endQueued) return;
    st.endQueued = true;
    queueMicrotask(() => _emitEnd(stream));
  }

  function _emitEnd(stream) {
    if (stream.readableEnded || stream.destroyed) return;
    stream._readableState.endQueued = true;
    stream.readableEnded = true;
    stream.readable = false;
    stream.emit('end');
    stream._autoClose();
  }

  const Readable = _callable(class Readable extends Stream {
    constructor(options) {
      super();
      _initReadable(this, options);
    }

    get readableLength() { return this._readableState.length; }

    isPaused() { return this._readableState.paused; }

    setEncoding(enc) {
      const st = this._readableState;
      st.decoder = _makeDecoder(enc);
      if (st.objectMode) return this;
      // What arrived before the call is decoded too.
      const held = st.buffer;
      st.buffer = [];
      st.length = 0;
      for (const c of held) _hold(this, st.decoder.write(c));
      if (st.ended) _hold(this, st.decoder.end());
      return this;
    }

    _read(size) {
      const fn = this._readableState.readFn;
      if (fn) fn.call(this, size);
    }

    _destroy(err, cb) {
      const fn = this._readableState.destroyFn;
      if (fn) fn.call(this, err, cb);
      else cb(err);
    }

    push(chunk, encoding) {
      const st = this._readableState;
      if (this.destroyed) return false;
      if (chunk === null) {
        st.reading = false;
        if (!st.ended) {
          st.ended = true;
          if (st.decoder && !st.objectMode) _hold(this, st.decoder.end());
          _announce(this);
        }
        return false;
      }
      let val = chunk;
      if (!st.objectMode) {
        val = _toChunk(chunk, encoding);
        if (val === undefined || val.length === 0) {
          _retryLater(this);
          return st.length < st.highWaterMark;
        }
        if (st.decoder && (typeof val === 'string' || val instanceof Uint8Array)) val = st.decoder.write(val);
      }
      st.reading = false;
      _hold(this, val);
      _announce(this);
      return st.length < st.highWaterMark;
    }

    read(n) {
      const st = this._readableState;
      _fill(this, n);
      if (this.destroyed || n === 0) return null;
      if (st.buffer.length === 0) {
        if (st.ended) _queueEnd(this);
        return null;
      }
      const first = st.buffer[0];
      let out;
      if (st.objectMode || typeof first === 'string' || n === undefined || n === null) {
        out = _take(this);
      } else {
        const Buf = _getBuffer();
        const chunks = [];
        let got = 0;
        while (st.buffer.length && got < n) {
          const need = n - got;
          const head = st.buffer[0];
          if (head.length <= need) {
            chunks.push(_take(this));
            got += head.length;
          } else {
            chunks.push(head.subarray(0, need));
            st.buffer[0] = head.subarray(need);
            st.length -= need;
            got += need;
          }
        }
        out = chunks.length === 1 ? chunks[0] : (Buf.concat ? Buf.concat(chunks) : chunks[0]);
      }
      if (st.buffer.length === 0 && st.ended) _queueEnd(this);
      else if (this.listenerCount('readable') > 0) _nudge(this);
      return out;
    }

    _autoClose() { _emitClose(this); }

    on(event, listener) {
      super.on(event, listener);
      const st = this._readableState;
      if (event === 'data' && !st.paused) {
        st.flowing = true;
        _drain(this);
      } else if (event === 'readable') {
        _nudge(this);
      }
      return this;
    }

    pause() {
      const st = this._readableState;
      st.paused = true;
      st.flowing = false;
      return this;
    }

    resume() {
      const st = this._readableState;
      st.paused = false;
      st.flowing = true;
      _drain(this);
      return this;
    }

    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.readable = false;
      this._readableState.buffer.length = 0;
      this._readableState.length = 0;
      _runDestroy(this, err);
      return this;
    }

    // One chunk at a time through read(), so a source without an end can be
    // left with `break`; that destroys the stream, as in Node.
    async *[Symbol.asyncIterator]() {
      let failure = null;
      let waiter = null;
      const wake = () => {
        if (waiter) { const w = waiter; waiter = null; w(); }
      };
      const onError = (e) => { failure = e || new Error('stream error'); wake(); };

      this._readableState.flowing = false;
      this.on('readable', wake);
      this.on('end', wake);
      this.on('error', onError);
      this.on('close', wake);
      try {
        while (true) {
          const chunk = this.read();
          if (chunk !== null) { yield chunk; continue; }
          if (failure || this.errored) throw failure || this.errored;
          if (this.readableEnded || this.closed) return;
          await new Promise((r) => { waiter = r; });
        }
      } finally {
        this.removeListener('readable', wake);
        this.removeListener('end', wake);
        this.removeListener('error', onError);
        this.removeListener('close', wake);
        if (!this.readableEnded) this.destroy();
      }
    }

    static from(iterable, options) {
      const opts = { objectMode: true, ...(options || {}) };
      const r = new Readable(opts);
      (async () => {
        try {
          if (typeof iterable === 'string' || iterable instanceof Uint8Array) {
            r.push(iterable);
          } else {
            for await (const item of iterable) {
              if (r.destroyed) return;
              r.push(item);
            }
          }
          r.push(null);
        } catch (err) {
          r.destroy(err);
        }
      })();
      return r;
    }
  }, (self, options) => {
    EventEmitter.call(self);
    _initReadable(self, options);
  });

  function _initWritable(self, options) {
    self.writable = true;
    self.writableEnded = false;
    self.writableFinished = false;
    self.destroyed = false;
    self.closed = false;
    self.errored = null;
    self._writableState = {
      objectMode: !!(options && options.objectMode),
      corked: 0,
      queue: [],
      endCallbacks: [],
      writing: false,
      finalCalled: false,
      writeFn: (options && typeof options.write === 'function') ? options.write : null,
      finalFn: (options && typeof options.final === 'function') ? options.final : null,
      destroyFn: (options && typeof options.destroy === 'function') ? options.destroy : null,
    };
  }

  const Writable = _callable(class Writable extends Stream {
    constructor(options) {
      super();
      _initWritable(this, options);
    }

    _write(chunk, encoding, cb) {
      const fn = this._writableState.writeFn;
      if (fn) fn.call(this, chunk, encoding, cb);
      else cb();
    }

    _final(cb) {
      const fn = this._writableState.finalFn;
      if (fn) fn.call(this, cb);
      else cb();
    }

    _destroy(err, cb) {
      const fn = this._writableState.destroyFn;
      if (fn) fn.call(this, err, cb);
      else cb(err);
    }

    cork() { this._writableState.corked++; }

    uncork() {
      const st = this._writableState;
      if (st.corked > 0) st.corked--;
      if (st.corked === 0) this._processQueue();
    }

    write(chunk, encodingOrCb, cb) {
      const st = this._writableState;
      const encoding = typeof encodingOrCb === 'string' ? encodingOrCb : 'utf8';
      const callback = typeof encodingOrCb === 'function' ? encodingOrCb : cb;
      if (this.destroyed) {
        if (typeof callback === 'function') callback(this.errored || _destroyedError());
        return false;
      }
      if (this.writableEnded) {
        const err = new Error('write after end');
        err.code = 'ERR_STREAM_WRITE_AFTER_END';
        if (typeof callback === 'function') callback(err);
        else this.emit('error', err);
        return false;
      }
      const data = st.objectMode ? chunk : _toChunk(chunk, encoding);
      st.queue.push({ data, encoding, callback });
      if (st.corked === 0) this._processQueue();
      return !st.writing && st.queue.length === 0;
    }

    _processQueue() {
      const st = this._writableState;
      if (st.writing || this.destroyed || st.corked > 0) return;
      const item = st.queue.shift();
      if (!item) {
        if (this.writableEnded) this._runFinal();
        else this.emit('drain');
        return;
      }
      st.writing = true;
      this._write(item.data, item.encoding, (err) => {
        st.writing = false;
        if (err) {
          if (typeof item.callback === 'function') item.callback(err);
          this.destroy(err); // as in Node: nothing more is written
          return;
        }
        if (typeof item.callback === 'function') item.callback(null);
        this._processQueue();
      });
    }

    // 'finish' and 'close' come after end() has returned, so a listener added
    // right after it still hears them.
    _runFinal() {
      const st = this._writableState;
      if (st.finalCalled) return;
      st.finalCalled = true;
      this._final((err) => queueMicrotask(() => {
        if (this.destroyed) return;
        if (err) { this.destroy(err); return; }
        this.writableFinished = true;
        this.writable = false;
        for (const done of st.endCallbacks.splice(0)) done();
        this.emit('finish');
        this._autoClose();
      }));
    }

    _autoClose() { _emitClose(this); }

    end(chunkOrCb, encodingOrCb, cb) {
      let chunk, encoding = 'utf8', callback;
      if (typeof chunkOrCb === 'function') { callback = chunkOrCb; }
      else {
        chunk = chunkOrCb;
        if (typeof encodingOrCb === 'function') callback = encodingOrCb;
        else { encoding = encodingOrCb || 'utf8'; callback = cb; }
      }
      if (typeof callback === 'function') {
        if (this.writableFinished) queueMicrotask(() => callback());
        else if (this.destroyed) queueMicrotask(() => callback(this.errored || _destroyedError()));
        else this._writableState.endCallbacks.push(callback);
      }
      if (chunk !== undefined && chunk !== null && !this.writableEnded) {
        this.write(chunk, encoding);
      }
      this.writableEnded = true;
      this._writableState.corked = 0;
      this._processQueue();
      return this;
    }

    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.writable = false;
      // Whoever waits for a write or for end() hears that it will not happen.
      const st = this._writableState;
      const waiting = [...st.queue.splice(0).map((item) => item.callback), ...st.endCallbacks.splice(0)]
        .filter((fn) => typeof fn === 'function');
      if (waiting.length) {
        queueMicrotask(() => { for (const fn of waiting) fn(err || _destroyedError()); });
      }
      _runDestroy(this, err);
      return this;
    }
  }, (self, options) => {
    EventEmitter.call(self);
    _initWritable(self, options);
  });

  // A Readable whose writable half is an inner Writable. The half only queues:
  // each chunk goes to the Duplex's own _write / _final, so a subclass that
  // overrides them gets its data and `this` is always the Duplex.
  function _initDuplex(self, options) {
    _initReadable(self, options);
    self.writable = true;
    self._duplexFns = {
      write: (options && typeof options.write === 'function') ? options.write : null,
      final: (options && typeof options.final === 'function') ? options.final : null,
    };
    const half = new Writable({ objectMode: !!(options && options.objectMode) });
    half._write = (chunk, encoding, cb) => self._write(chunk, encoding, cb);
    half._final = (cb) => self._finishWrites(cb);
    half.on('drain', () => self.emit('drain'));
    half.on('finish', () => self.emit('finish'));
    half.on('error', (e) => self.destroy(e));
    half.on('close', () => {
      self.writable = false;
      if (self.readableEnded && !self.destroyed) _emitClose(self);
    });
    self._w = half;
  }

  const Duplex = _callable(class Duplex extends Readable {
    constructor(options) {
      super(options);
      _initDuplex(this, options);
    }
    get writableEnded() { return this._w.writableEnded; }
    get writableFinished() { return this._w.writableFinished; }
    _write(chunk, encoding, cb) {
      if (this._duplexFns.write) this._duplexFns.write.call(this, chunk, encoding, cb);
      else cb();
    }
    _final(cb) {
      if (this._duplexFns.final) this._duplexFns.final.call(this, cb);
      else cb();
    }
    _finishWrites(cb) { this._final(cb); }
    // Closed only when both halves are done.
    _autoClose() { if (this._w.closed) _emitClose(this); }
    cork() { this._w.cork(); }
    uncork() { this._w.uncork(); }
    write(chunk, encOrCb, cb) { return this._w.write(chunk, encOrCb, cb); }
    end(chunkOrCb, encOrCb, cb) { this._w.end(chunkOrCb, encOrCb, cb); return this; }
    destroy(err) {
      if (this.destroyed) return this;
      super.destroy(err);
      this.writable = false;
      this._w.destroy();
      return this;
    }
  }, (self, options) => {
    EventEmitter.call(self);
    _initDuplex(self, options);
  });

  function _initTransform(self, options) {
    self._transformFn = (options && typeof options.transform === 'function') ? options.transform : null;
    self._flushFn = (options && typeof options.flush === 'function') ? options.flush : null;
  }

  const Transform = _callable(class Transform extends Duplex {
    constructor(options) {
      super(options);
      _initTransform(this, options);
    }
    _write(chunk, encoding, cb) {
      this._transform(chunk, encoding, (err, data) => {
        if (!err && data !== undefined && data !== null) this.push(data);
        cb(err);
      });
    }
    // _final belongs to the subclass; the flush and the end follow it.
    _finishWrites(cb) {
      this._final((finalErr) => {
        if (finalErr) { cb(finalErr); return; }
        this._flush((err, data) => {
          if (!err) {
            if (data !== undefined && data !== null) this.push(data);
            this.push(null);
          }
          cb(err);
        });
      });
    }
    _transform(chunk, encoding, cb) {
      if (this._transformFn) this._transformFn.call(this, chunk, encoding, cb);
      else cb(null, chunk);
    }
    _flush(cb) {
      if (this._flushFn) this._flushFn.call(this, cb);
      else cb();
    }
  }, (self, options) => {
    EventEmitter.call(self);
    _initDuplex(self, options);
    _initTransform(self, options);
  });

  const PassThrough = _callable(class PassThrough extends Transform {
    _transform(chunk, _encoding, cb) { cb(null, chunk); }
  }, (self, options) => Transform.call(self, options));

  function finished(stream, optsOrCb, cb) {
    const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
    const opts = (typeof optsOrCb === 'object' && optsOrCb) || {};
    let settled = false;
    const readDone = () => opts.readable === false || !stream.readable || !!stream.readableEnded;
    const writeDone = () => opts.writable === false || !stream.writable || !!stream.writableFinished;
    const done = (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      if (typeof callback === 'function') callback(err || undefined);
    };
    const onError = (err) => done(err);
    const onClose = () => done();
    const onEnd = () => { if (writeDone()) done(); };
    const onFinish = () => { if (readDone()) done(); };
    const cleanup = () => {
      if (typeof stream.removeListener !== 'function') return;
      stream.removeListener('error', onError);
      stream.removeListener('close', onClose);
      stream.removeListener('end', onEnd);
      stream.removeListener('finish', onFinish);
    };
    stream.once('error', onError);
    stream.once('close', onClose);
    stream.once('end', onEnd);
    stream.once('finish', onFinish);
    // Already over: no further event would settle this.
    const known = stream.readable !== undefined || stream.writable !== undefined;
    if (stream.errored || stream.closed || (known && readDone() && writeDone())) {
      queueMicrotask(() => done(stream.errored));
    }
    return cleanup;
  }

  function pipeline(...args) {
    const last = args[args.length - 1];
    const hasCb = typeof last === 'function';
    const cb = hasCb ? last : null;
    const streams = hasCb ? args.slice(0, -1) : args;
    if (streams.length < 2) {
      const err = new TypeError('pipeline requires at least two streams');
      if (cb) { queueMicrotask(() => cb(err)); return undefined; }
      throw err;
    }
    let settled = false;
    const settle = (err) => {
      if (settled) return;
      settled = true;
      if (cb) cb(err);
    };
    const fail = (err) => {
      if (settled) return;
      for (const s of streams) {
        if (s && !s.destroyed && typeof s.destroy === 'function') s.destroy();
      }
      settle(err);
    };
    for (let i = 0; i < streams.length; i++) {
      streams[i].once('error', fail);
      if (i < streams.length - 1) streams[i].pipe(streams[i + 1]);
    }
    const tail = streams[streams.length - 1];
    // Whether anyone reads what the last stream puts out is not its concern.
    finished(tail, { readable: false }, settle);
    return tail;
  }

  const promises = Object.freeze({
    pipeline: (...streams) => new Promise((resolve, reject) => {
      pipeline(...streams, (err) => (err ? reject(err) : resolve()));
    }),
    finished: (stream, opts) => new Promise((resolve, reject) => {
      finished(stream, opts, (err) => (err ? reject(err) : resolve()));
    }),
  });

  // `require('stream')` is the Stream constructor itself, as in Node.
  window.__jasperNodeStream = Object.freeze(Object.assign(Stream, {
    Stream,
    Readable,
    Writable,
    Duplex,
    Transform,
    PassThrough,
    pipeline,
    finished,
    promises,
  }));
})();
